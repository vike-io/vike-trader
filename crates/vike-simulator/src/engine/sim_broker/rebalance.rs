//! The REBALANCE to target weights, the simulator's half: the one law both engines work a rebalance with
//! (`vike_execution::rebalance`'s `RebalanceLaw`, its module doc is the rule), over this broker as its seam.
//!
//! * **Ask** ([`OrderBrokerSimulator::rebalance`], the order seam's verb). The broker stamps the request with the
//!   mount's next id (`vike_model::RebalanceRequest::id`, decision 0313) and answers it: the rebalance's own events
//!   are heard under it. A request the law refuses on the book now is ONE `Denied` there in
//!   `vike_model::RefusalOrderDenial::BrokenRebalance`'s word, the reason the refusal's words, with one row in
//!   [`OrderBrokerSimulator::dropped`], and nothing is sent; any other waits for the boundary after the hook, as the
//!   live core's drain journals it for its boundary, so its children take their ids after every id the hook minted.
//! * **Accept** (that boundary, the head of `OrderBrokerSimulator::drive_rebalances`; with an in-bar rule on, right
//!   after the step's bar hooks, `OrderBrokerSimulator::after_decide`, so the rules stage its children as the
//!   hooks' own orders), the requests in the order asked. At most one rebalance works a mount (a plain run is one
//!   mount): a new one REPLACES the one in flight (the owner's ruling 3), whose working children are cancelled and
//!   which ends `Canceled` by its user first (`CancelCause::User`, no words: journal format 41's
//!   `vike_execution::rebalance::RebalanceEnd`). An accepted request is heard as `Accepted` under its id, as the
//!   live core tells it; one the book moved under since its ask is refused there as at the ask; one its strategy
//!   cancelled by its id before the boundary ends `Canceled` by its user, nothing of it sent. A cancel and a
//!   refusal land at once
//!   here, so the law steps on at that boundary, on the book at the close, until it waits for a fill: wave 0
//!   ended, it plans; every reduction refused at its intake, it releases (its increases then fill at the next
//!   open, never at the open before the decision).
//! * **Children** are the law's acts, carried out in order through the verbs a strategy's own order takes: a
//!   child is `OrderBroker::place` of a MARKET order labelled `<leg>/<label>` (so the mount's latch, the trading
//!   status, the leverage cap, the cash rules, `vike_risk::RiskGate` and the PIT grid judge it as a hand-placed one),
//!   which mints the mount's next id; the id `place` returns is named back to the law at once
//!   (`RebalanceLaw::placed`), once per child, a refused one included, before the law's next step, and the child's
//!   fills and events carry it and, as `rebalance_strategy_id`, the rebalance's id
//!   (`OrderBrokerSimulator::rebalance_children`). A cancel is `OrderBroker::cancel` of an id the law names; a leg
//!   the law sends nothing on is `Denied` under the mount's next id (as `OrderBroker::deny` mints one) in the law's
//!   denial with a `dropped` row, its rebalance's id beside it; and the end is ONE order event under the rebalance's
//!   own id (`Filled`, or `Canceled` in the law's words), filed after its children's ends (but for a step carried
//!   while a fill is delivered, whose ends wait: `forget_ended_orders`).
//! * **The release follows the live core** (`StrategyEngine::release_step`): the core drives its rebalances at
//!   its drain-loop boundary AFTER the moment's strategy step, and over a bar-clock paper book fills the released
//!   increases at that bar's own open (`fill_at_open`). So the bar loop drives every law after the step's
//!   strategy hooks (`on_bar`, `after_decide`) and before its equity point, at THIS bar's fill
//!   point ([`RebalancePoint`]): the increases a release places fill there through the lane's own fill path,
//!   after every fill of that open, and every hook of the step read the book before them, as a live hook does.
//!   The loop tests nothing new for it (F0): a rebalance in flight sets a bit of [`OrderBrokerSimulator::after_step`],
//!   the byte the loop already tested there for the closed-trade marks (`note_rebalances` keeps it true).
//!   Under `InBarRules::fill_at_close` the reductions fill at the decision bar's close, which this engine walks
//!   at the head of the next step, and the core releases right after that close in the same moment: so the
//!   release there follows the close pass at once (P7b: the shared-cash pass's tail,
//!   `StrategyEngine::release_after_pass` at the end of the HIGHEST-index leg's walk), before the next hooks.
//!   A law whose children ended outside any fill pass (a not-active policy's or a latch's cancel) moves at the
//!   same per-step point. A reduction that has not ended (deferred) holds the release to the step where the last
//!   one ends.
//! * **Order.** Both waves' children are SENT in request order and FILL in the one fill order both engines share
//!   (the series order: the core's moment runs each phase in the simulator's order; the shared-cash lane admits
//!   them by its own rank); no fill-ordering rule of its own. Wave 2 fills after all of the step's fills at its
//!   open.
//! * **External cancel.** The strategy's `OrderBroker::cancel` of the rebalance's id or of a child's, and
//!   [`OrderBrokerSimulator::cancel_all`] on a leg's symbol, END it (`end_by`): its working children are
//!   cancelled, nothing more is sent. A cancel the law itself sends is carried while the law is out of
//!   [`OrderBrokerSimulator::rebalances`], so it never interrupts its own rebalance.
//! * **A modify of it is refused** (the owner's ruling of 2026-11-30, (а)): the strategy's `OrderBroker::modify`
//!   of the rebalance's own id or of a child's is heard as `ModifyDenied` in
//!   `vike_model::RefusalOrderDenial::RebalanceChild`'s words, with a [`OrderBrokerSimulator::dropped`] row, and the child
//!   keeps its terms; to change it, the strategy cancels the rebalance. The live core refuses it alike.
//!
//! The book the law reads (spec §2.1): the equity the target-percent verb sizes on
//! ([`OrderBrokerSimulator::sizing_equity`] of the first leg), the cash a spot buy may spend
//! (`OrderBrokerSimulator::rebalance_free_cash`: the equity less the holdings, by the shared law's one function, so
//! the live core reads the same bits), each leg's position as the mount holds it (the exchange's own book on a
//! plain run, never the latency shadow; a portfolio mount's attributed row), its price at the plan (the
//! step's close) or at the release (the step's fill point), its contract in its quote money with the rate in
//! force (`OrderBrokerSimulator::quote_value_of_index`), the gate's grid, `Cash` for a symbol of
//! `StrategyEngineConfig::cash_symbols`, the taker fee, the mount's leverage cap and gross, and the free buying
//! power when the gate's margin is armed. A tick run (`StrategyEngine::run_ticks`) has no release phase, so
//! it refuses a rebalance in words; a trade-count run (decision 0315) refuses one by name
//! (`vike_execution::rebalance::RebalanceBroken::CountBars`, the owner's Т3), as the live core refuses a count mount's.

use vike_execution::rebalance::{
    RebalanceAct, RebalanceBook, RebalanceBookLeg, RebalanceBroken, RebalanceEnd, RebalanceLaw,
    RebalanceSeam,
};
use vike_marketdata::{Bar, Symbol};
use vike_math::summation::compensated_sum;
use vike_model::events::CancelCause;
use vike_model::{
    Grid, MarginMode, OrderBroker, OrderEventKind, OrderPlacement, OrderStrategyId,
    RebalanceRequest, RefusalBacktestOrder, RefusalOrderDenial, SymbolId,
};

use super::state::OrderBrokerSimulator;
use crate::refusals::{Refused, drop_order};

/// Where a rebalance's book prices its legs and its released increases fill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RebalancePoint {
    /// The plan, in a hook: each leg's last price (the step's close in `on_bar`).
    Close,
    /// A release at step `step`'s open: its first sub-bar's on the per-symbol lane (`walk`), else its bar's.
    Open { step: usize, walk: bool },
    /// A release at step `.0`'s close, where `InBarRules::fill_at_close` fills a market order.
    CloseOf(usize),
}

/// The simulator as a rebalance's seam, under its current mount, its legs priced at `point`.
struct RebalanceView<'a> {
    sim: &'a OrderBrokerSimulator,
    point: RebalancePoint,
}

impl RebalanceSeam for RebalanceView<'_> {
    fn book(&self, request: &RebalanceRequest) -> Result<RebalanceBook, RebalanceBroken> {
        let sim = self.sim;
        // one account a run: every leg trades on it
        let account = Symbol::new(sim.venue.as_deref().unwrap_or_default());
        let limits = sim.risk_gate.as_ref().map(|g| &*g.limits);
        let mut legs = Vec::with_capacity(request.legs.len());
        for want in &request.legs {
            let si = sim
                .order_si(want.leg.as_str())
                .ok_or(RebalanceBroken::Undeclared { leg: want.leg })?;
            // a converted symbol with no rate in force yet has none to size by: the law holds the leg
            let converted = matches!(sim.quote_conversion_by_si.get(si), Some(Some(_)));
            let rate = match sim.quote_rate_of(si) {
                Some(rate) => rate.get(),
                None if converted => f64::NAN,
                None => 1.0,
            };
            let none = Grid { tick_size: None, lot_size: None, min_notional: None, min_qty: None };
            legs.push(RebalanceBookLeg {
                leg: want.leg,
                account,
                weight: want.weight,
                position: sim.leverage_row_held(si),
                price: sim.rebalance_price(si, self.point),
                value: sim.quote_value_of_index(si),
                rate,
                grid: sim.gate_grid(si).unwrap_or(none),
                margin_mode: if sim.cash_by_si[si] { MarginMode::Cash } else { MarginMode::Cross },
                margin_rate: limits
                    .and_then(|l| l.initial_margin_for(sim.symbol_of(si)))
                    .unwrap_or(1.0),
            });
        }
        let first = match request.legs.first() {
            Some(leg) => sim.order_si(leg.leg.as_str()).unwrap_or_else(|| sim.own_slot()),
            None => sim.own_slot(),
        };
        let equity = sim.sizing_equity(first);
        let mount = sim.mounts.get(sim.mount);
        let max_leverage = match mount {
            Some(m) => m.budget.and_then(|b| b.max_leverage),
            None => sim.max_mount_leverage,
        };
        // the mount's rows as its leverage judge reads them (`leverage_refusal`), at each slot's mark
        let mount_gross = if max_leverage.is_some() {
            let slots = sim.cross_section().iter().filter(|&&i| mount.is_none_or(|m| m.hears[i]));
            compensated_sum(slots.map(|&i| {
                sim.value_of_index(i).gross_notional(sim.leverage_row_held(i), sim.symbol[i].price)
            }))
        } else {
            0.0
        };
        // the gate's buying power as it judges an opening order (`gate_verdict`): no closing credit
        let buying_power = limits.and_then(|l| {
            let initial_margin = l.initial_margin_for(sim.symbol_of(first))?;
            let spend = vike_risk::capped_equity(l.max_sizing_equity, equity);
            let used = sim.margin_in_use_pending_aware(initial_margin, None);
            Some(vike_model::free_buying_power(
                spend,
                used,
                0.0,
                l.required_free_buying_power_percent,
            ))
        });
        Ok(RebalanceBook {
            equity,
            free_cash: sim.rebalance_free_cash(),
            commission_rate: sim.taker_commission,
            max_leverage,
            mount_gross,
            buying_power,
            legs,
            ..RebalanceBook::default()
        })
    }

    fn works(&self, order: OrderStrategyId) -> bool {
        let sim = self.sim;
        let key = sim.key_of(order);
        let filed = sim.order_ids.get(&key);
        filed.is_some_and(|&(si, qid)| sim.leg_lives(si, qid))
            || sim
                .symbol
                .get(OrderBrokerSimulator::HFT_SI)
                .is_some_and(|st| st.emulated.contains_key(&key))
    }

    /// The ids of the mount's working orders on `leg` placed through the seam (on the book, or parked as an OTO
    /// child) whose reduce-only flag is `reduce_only`, and with `false` its emulated parents on the mounted symbol,
    /// in the order they were placed (by id: a mount mints them in that order). Every seam order is listed,
    /// whatever its label; an inherent verb's order has no id, so it is not, and wave 0 leaves it working; an
    /// emulated parent's child is its parent's, not listed.
    fn working_on(&self, leg: Symbol, reduce_only: bool) -> Vec<OrderStrategyId> {
        let sim = self.sim;
        let Some(slot) = sim.order_si(leg.as_str()) else { return Vec::new() };
        let mut ids = Vec::new();
        for (&key, &(si, qid)) in sim.order_ids.iter() {
            let id = match OrderBrokerSimulator::split_key(key) {
                Some((m, id)) if m == sim.mount => id,
                Some(_) => continue,
                None => Some(key),
            };
            let Some(id) = id.filter(|_| si == slot && !super::emulated::is_child(key)) else {
                continue;
            };
            if sim.leg_lives(si, qid)
                && sim.resting_order(si, qid).is_some_and(|o| o.reduce_only == reduce_only)
            {
                ids.push(id);
            }
        }
        if !reduce_only && slot == OrderBrokerSimulator::HFT_SI {
            ids.extend(sim.symbol[slot].emulated.keys().copied());
        }
        ids.sort_unstable();
        ids
    }
}

impl OrderBrokerSimulator {
    /// REBALANCE the current mount to `request`'s target weights of its equity (the module doc), and answer the id
    /// the mount's counter stamped it with (`RebalanceRequest::id`): the law's reductions first, its increases sized
    /// once they ended, every child the mount's own market order. A request refused whole on the book now is one
    /// `Denied` in `RefusalOrderDenial::BrokenRebalance`'s word under its id and one row in [`Self::dropped`]; nothing is
    /// sent. Any other waits in [`Self::rebalance_asks`] for the boundary after the hook
    /// ([`Self::drive_rebalances`]), as the live core's drain journals it for its boundary.
    pub fn rebalance(&mut self, mut request: RebalanceRequest) -> OrderStrategyId {
        let id = self.mint_id();
        request.id = Some(id);
        // `books` is sized for the length of a tick replay alone (`run_ticks`)
        if !self.books.is_empty() {
            self.refuse_rebalance(&request, RefusalBacktestOrder::TickRunNoRebalance.into(), None);
            return id;
        }
        // a trade-count run rebalances nothing yet (the owner's Т3), refused as the live core refuses a count mount's
        if self.is_counted() {
            let broken = RebalanceBroken::CountBars;
            let error = broken.checked_error();
            self.refuse_rebalance(&request, broken.into(), error);
            return id;
        }
        let view = self.rebalance_view(RebalancePoint::Close);
        if let Err(broken) = RebalanceLaw::accept(request.clone(), &view, Vec::new()) {
            let error = broken.checked_error();
            self.refuse_rebalance(&request, broken.into(), error);
            return id;
        }
        self.rebalance_asks.push((self.mount, request, false));
        self.note_rebalances();
        id
    }

    /// `request` of the current mount refused whole by `why`: one `Denied` under its id in
    /// `RefusalOrderDenial::BrokenRebalance`, its `error` the refusal's own when it has one (as live's
    /// `DrainRefusal::rebalance`), and one row in [`Self::dropped`] on its first leg.
    fn refuse_rebalance(
        &mut self,
        request: &RebalanceRequest,
        why: Refused,
        error: Option<vike_errors::ErrorCode>,
    ) {
        let symbol = match request.legs.first() {
            Some(leg) => match self.order_si(leg.leg.as_str()) {
                Some(si) => self.symbols[si].as_str(),
                None => leg.leg.as_str(),
            },
            None => "",
        };
        drop_order!(self, symbol, &why, 0.0, 0.0);
        if let Some(id) = request.id {
            self.refused_as(self.key_of(id), RefusalOrderDenial::BrokenRebalance, error);
        }
    }

    /// The boundary's accept (the module doc's "Accept"): every request asked since the last boundary, in the order
    /// asked, each under its own mount. It REPLACES its mount's rebalance in flight; a request its strategy cancelled
    /// meanwhile then ends `Canceled` by its user (`CancelCause::User`), nothing of it sent; any other is accepted
    /// on the book at the close, or refused whole if the book moved since the ask. Reached from the head of
    /// [`Self::drive_rebalances`], and from `OrderBrokerSimulator::after_decide` when an in-bar rule is on.
    pub(super) fn accept_rebalance_asks(&mut self) {
        let hook = self.mount;
        for (mount, request, cancelled) in std::mem::take(&mut self.rebalance_asks) {
            self.mount = mount;
            self.accept_rebalance(request, cancelled);
        }
        self.mount = hook;
    }

    /// Accept `request` of the current mount at the boundary ([`Self::accept_rebalance_asks`]).
    fn accept_rebalance(&mut self, request: RebalanceRequest, cancelled: bool) {
        let Some(id) = request.id else { return };
        let key = self.key_of(id);
        let mut waits = Vec::new();
        if let Some(at) = self.rebalances.iter().position(|(m, _)| *m == self.mount) {
            let (_, mut old) = self.rebalances.remove(at);
            let acts = old.end_by(&self.rebalance_view(RebalancePoint::Close));
            waits = acts
                .iter()
                .filter_map(|act| match act {
                    RebalanceAct::Cancel(order) => Some(*order),
                    _ => None,
                })
                .collect();
            self.carry_rebalance(&mut old, acts);
        }
        if cancelled {
            self.forget_ended_orders();
            // its user's end, heard as the core hears it (`RebalanceEnd::heard`)
            let end = RebalanceEnd::Canceled { cause: CancelCause::User, error: None };
            self.file_event(key, end.heard());
            return;
        }
        let view = self.rebalance_view(RebalancePoint::Close);
        match RebalanceLaw::accept(request.clone(), &view, waits) {
            Err(broken) => {
                let error = broken.checked_error();
                self.refuse_rebalance(&request, broken.into(), error);
            }
            Ok((mut law, acts)) => {
                // its lifecycle is heard under its id, as live's: `Accepted` first, after what ended before it
                self.forget_ended_orders();
                self.file_event(key, OrderEventKind::Accepted);
                let (mut ended, _) = self.carry_rebalance(&mut law, acts);
                // A cancel or a refusal lands at once here, so the law steps on at this boundary, on the book at
                // the close, until it waits for a fill: wave 0 ended, the plan made; every reduction refused at its
                // intake, the release made (no fill pass would ever run for a child that rests nowhere).
                while !ended {
                    let acts = law.drive(&self.rebalance_view(RebalancePoint::Close));
                    if acts.is_empty() {
                        break;
                    }
                    ended = self.carry_rebalance(&mut law, acts).0;
                }
                if !ended {
                    self.rebalances.push((self.mount, law));
                }
            }
        }
    }

    /// Keep [`Self::after_step`]'s rebalance bit true to the book: set while one is asked or in flight, so the bar
    /// loop's one test after the step's hooks reaches `StrategyEngine::release_step`; clear once none is.
    fn note_rebalances(&mut self) {
        if self.rebalances.is_empty() && self.rebalance_asks.is_empty() {
            self.after_step &= !Self::AFTER_STEP_REBALANCE;
        } else {
            self.after_step |= Self::AFTER_STEP_REBALANCE;
        }
    }

    /// Accept the requests asked since the last boundary ([`Self::accept_rebalance_asks`]), then drive every
    /// rebalance in flight at `point`, each under its own mount, and carry out its acts: what the release phase
    /// runs. Returns the children the drive placed that rest on a book now, `(slot, qid)` in the order they were
    /// sent, for that phase to fill at `point` (an accept's wave 0 rests for the next fill pass). Nothing allocated
    /// while nothing moves.
    pub(crate) fn drive_rebalances(&mut self, point: RebalancePoint) -> Vec<(usize, u64)> {
        if !self.rebalance_asks.is_empty() {
            self.accept_rebalance_asks();
        }
        // out for the drive: a cancel a law sends is no external cancel of its own rebalance
        let mut laws = std::mem::take(&mut self.rebalances);
        let hook = self.mount;
        let mut placed = Vec::new();
        laws.retain_mut(|(mount, law)| {
            self.mount = *mount;
            let acts = law.drive(&self.rebalance_view(point));
            let (ended, mut sent) = self.carry_rebalance(law, acts);
            placed.append(&mut sent);
            !ended
        });
        self.mount = hook;
        laws.append(&mut self.rebalances);
        self.rebalances = laws;
        self.note_rebalances();
        placed
    }

    /// Whether a working child of any rebalance rests on a symbol after `symbols[si]` (on its book, held or in
    /// flight): that symbol's pass, still to come in this step's per-symbol fills, releases instead
    /// (`StrategyEngine::release_after_pass`).
    pub(crate) fn rebalance_child_rests_after(&self, si: usize) -> bool {
        self.rebalances.iter().any(|(mount, law)| {
            // each law's ids are its own mount's
            let key = |id| {
                if self.mounts.is_empty() { id } else { Self::mount_key(*mount, Some(id)) }
            };
            law.children.iter().filter_map(|child| child.id).any(|id| {
                let order = self.order_ids.get(&key(id));
                order.is_some_and(|&(slot, qid)| slot > si && self.leg_lives(slot, qid))
            })
        })
    }

    /// The current mount's rebalance in flight whose own id is `order`, or one of whose children it names (the law
    /// decides that: `RebalanceLaw::names_child`); its place in [`Self::rebalances`].
    fn rebalance_naming(&self, order: OrderStrategyId) -> Option<usize> {
        let names = |law: &RebalanceLaw| law.request.id == Some(order) || law.names_child(order);
        self.rebalances.iter().position(|(m, law)| *m == self.mount && names(law))
    }

    /// `OrderBroker::cancel`'s half: `order` names the current mount's rebalance or one of its children, so the
    /// rebalance ends, cancelled by the strategy; or a request of the mount asked and not accepted yet, which the
    /// boundary then ends instead of accepting it (`accept_rebalance`). `false` iff it names none.
    pub(super) fn cancel_rebalance(&mut self, order: OrderStrategyId) -> bool {
        if let Some(at) = self.rebalance_naming(order) {
            self.end_rebalance_at(at);
            return true;
        }
        let mount = self.mount;
        let asked =
            self.rebalance_asks.iter_mut().find(|(m, r, _)| *m == mount && r.id == Some(order));
        match asked {
            Some((_, _, cancelled)) => {
                *cancelled = true;
                true
            }
            None => false,
        }
    }

    /// `OrderBroker::modify`'s half: `order` names the current mount's rebalance in flight or one of its children,
    /// so the modify is REFUSED (the owner's ruling of 2026-11-30, (а)): heard as `ModifyDenied` in
    /// `RefusalOrderDenial::RebalanceChild`'s words, with one [`Self::dropped`] row (the child's symbol and size as it
    /// rests; none for the rebalance's own id) as the other modify refusals keep, and the child keeps its terms.
    /// `false` iff it names neither: the modify goes on as any other.
    pub(super) fn refuse_rebalance_child_modify(&mut self, order: OrderStrategyId) -> bool {
        if self.rebalance_naming(order).is_none() {
            return false;
        }
        let key = self.key_of(order);
        let filed = self.order_ids.get(&key).copied();
        let (si, size) = match filed {
            Some((si, qid)) => (Some(si), self.seam_order_out(si, qid).map_or(0.0, |o| o.size)),
            None => (None, 0.0),
        };
        let denial = RefusalOrderDenial::RebalanceChild;
        let symbol = si.map_or("", |si| self.symbols[si].as_str());
        drop_order!(self, symbol, &denial, size, 0.0);
        let error = vike_errors::NestedError::new(denial.error_code());
        self.refused_modify(key, OrderEventKind::ModifyDenied { error, denial });
        true
    }

    /// [`Self::cancel_all`]'s half: the current mount's rebalance with a leg on `symbols[si]` ends, cancelled
    /// by the strategy.
    pub(super) fn end_rebalance_on(&mut self, si: usize) {
        let on = |law: &RebalanceLaw| {
            law.request.legs.iter().any(|l| self.order_si(l.leg.as_str()) == Some(si))
        };
        let at = self.rebalances.iter().position(|(m, law)| *m == self.mount && on(law));
        if let Some(at) = at {
            self.end_rebalance_at(at);
        }
    }

    /// End the rebalance at `at` of [`Self::rebalances`], cancelled by the strategy: its working children
    /// cancelled, nothing more sent.
    fn end_rebalance_at(&mut self, at: usize) {
        let (_, mut law) = self.rebalances.remove(at);
        let acts = law.end_by(&self.rebalance_view(RebalancePoint::Close));
        self.carry_rebalance(&mut law, acts);
        self.note_rebalances();
    }

    /// The seam a law reads this broker through, at `point`.
    fn rebalance_view(&self, point: RebalancePoint) -> RebalanceView<'_> {
        RebalanceView { sim: self, point }
    }

    /// Carry out `acts` of the current mount's rebalance `law`, in order (the module doc's children): each child
    /// placed is named back to the law with the id `place` returned, before the next act. Returns whether it ended,
    /// and the children placed that rest on a book now.
    fn carry_rebalance(
        &mut self,
        law: &mut RebalanceLaw,
        acts: Vec<RebalanceAct>,
    ) -> (bool, Vec<(usize, u64)>) {
        let mut ended_now = false;
        let mut placed = Vec::new();
        // the ends of what ended before this step (its children's), filed ahead of what the step does
        if !acts.is_empty() {
            self.forget_ended_orders();
        }
        let rebalance = law.request.id;
        for act in acts {
            match act {
                RebalanceAct::Cancel(order) => OrderBroker::cancel(self, order),
                RebalanceAct::Place(child) => {
                    let heard = self.seam_ended.len();
                    let (side, qty) = (child.side, child.qty);
                    // a child's leg is declared: the law refused an undeclared one (`RebalanceBroken::Undeclared`)
                    let leg =
                        OrderBroker::symbol(self, child.leg.as_str()).unwrap_or(SymbolId::UNTRADED);
                    let market = OrderPlacement::Market;
                    let id = OrderBroker::place(
                        self,
                        leg,
                        &child.label,
                        side,
                        qty,
                        market,
                        child.reduce_only,
                    );
                    law.placed(id);
                    let key = self.key_of(id);
                    // its fills and events carry the rebalance's id: a refusal at its intake, filed just now, too
                    self.mark_rebalance_child(key, rebalance, heard);
                    // a refused child files no order
                    let filed = self.order_ids.get(&key).copied();
                    if let Some((si, qid)) = filed.filter(|&(si, qid)| self.leg_rests(si, qid)) {
                        placed.push((si, qid));
                    }
                }
                RebalanceAct::Deny { leg, label: _, denial, refusal } => {
                    let symbol = match self.order_si(leg.as_str()) {
                        Some(si) => self.symbols[si].as_str(),
                        None => leg.as_str(),
                    };
                    drop_order!(self, symbol, &refusal, 0.0, 0.0);
                    // a leg that sends nothing is heard under the mount's next id, as `OrderBroker::deny`'s, in the
                    // law's error, as live's drain hears it
                    let heard = self.seam_ended.len();
                    let id = self.mint_id();
                    let key = self.key_of(id);
                    self.refused_as(key, denial, refusal.checked_error());
                    self.mark_rebalance_child(key, rebalance, heard);
                }
                RebalanceAct::End(end) => {
                    // its children's ends are filed first, so the strategy hears the rebalance's last
                    self.forget_ended_orders();
                    if let Some(id) = rebalance {
                        self.file_event(self.key_of(id), end.heard());
                    }
                    ended_now = true;
                }
            }
        }
        (ended_now, placed)
    }

    /// The order `key` is a child of the rebalance `rebalance`: the events filed for it since `heard`
    /// (`Self::seam_ended`'s length then) carry the rebalance's id, and a filed child is kept in
    /// `Self::rebalance_children` so its fills and its later events do too.
    fn mark_rebalance_child(
        &mut self,
        key: OrderStrategyId,
        rebalance: Option<OrderStrategyId>,
        heard: usize,
    ) {
        let Some(rebalance) = rebalance else { return };
        for event in &mut self.seam_ended[heard..] {
            if event.order_strategy_id == Some(key) {
                event.rebalance_strategy_id = Some(rebalance);
            }
        }
        if self.order_ids.contains_key(&key) {
            self.rebalance_children.push((key, rebalance));
        }
    }

    /// The price a rebalance's book prices `symbols[si]` at, at `point`.
    fn rebalance_price(&self, si: usize, point: RebalancePoint) -> f64 {
        match point {
            RebalancePoint::Close => self.symbol[si].price,
            RebalancePoint::Open { step, walk } => match self.symbol[si].sub[step].first() {
                Some(sub) if walk => sub.open,
                _ => self.bars[si][step].open,
            },
            RebalancePoint::CloseOf(step) => self.bars[si][step].close,
        }
    }

    /// The event a child released at `point` fills on, on the per-symbol lane: the step's first sub-bar or
    /// bar at its open, or the close point the bar lane walks at the head of the next step
    /// (`InBarRules::fill_at_close`), as `StrategyEngine::fill_step_gated_at_close` builds it. `None` at the plan.
    pub(crate) fn rebalance_event(&self, si: usize, point: RebalancePoint) -> Option<Bar> {
        match point {
            RebalancePoint::Close => None,
            RebalancePoint::Open { step, walk } => Some(match self.symbol[si].sub[step].first() {
                Some(sub) if walk => sub.clone(),
                _ => self.bars[si][step].clone(),
            }),
            RebalancePoint::CloseOf(step) => {
                let bar = &self.bars[si][step];
                Some(Bar { open: bar.close, high: bar.close, low: bar.close, ..bar.clone() })
            }
        }
    }
}
