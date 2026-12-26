//! The MOUNT leverage cap's resting orders in the backtest, the live core's law (decision 0249's amendment of
//! 2026-12-19): [`OrderBrokerSimulator::leverage_resting`] hands the one judge (`vike_risk::judge_mount_leverage`)
//! every order of the current mount still resting or held, by `vike_risk::MountLeverageRow::resting`'s one list of
//! rules, each order one leg at its own price ([`resting_leg`], through `vike_risk::mount_leverage_resting_leg`).
//!
//! - **The sources, this book's.** Per slot: `pending` (the maker law's quotes and an emulated parent's live child
//!   included), then each order still in flight under the opt-in latency model (`LatencyModelInFlightAction::Push`),
//!   then each order held for its release (`held`); then the OTO children parked for their parent's fill, each
//!   emulated parent's UNSENT remainder and each resting combo's legs, each on its own row. The mount is the order's
//!   (`OrderBrokerSimulator::mount_of` of its `qid`; a combo's, the mount that placed it); a plain run is its one
//!   mount.
//! - **As sent.** An order is counted as the venue will hold it: a modify still in flight applied, and one whose
//!   cancel is in flight (`LatencyModelInFlightAction::CancelQueueId`, or a mass cancel of its slot sent after it,
//!   `LatencyModelInFlightAction::CancelAll`, which spares the maker law's quotes) left out, as live counts an order
//!   whose cancel is out as gone.
//! - **Left out:** the verb's own unit (`own`, by queue id: the order a modify names and its list's legs). An order
//!   placed earlier in the same hook already rests here; the hook's cancels and size-only decreases are already
//!   applied (in flight under the latency model), as the live core counts them done first.
//! - **Linked** by index within the row as the order list links the legs (`OrderLists`' book): an OTO child to an
//!   earlier parent (a child whose parent is not here counts alone), OCO and OUO siblings as alternatives.
//! - **Unjudged:** an emulated parent's law's verbs (`OrderBrokerSimulator::leverage_judged` through its drive), as
//!   the live core lowers its children unjudged; the parent's unsent remainder counts beside every verb judged.
//! - **Released together:** the orders due at one release moment are judged one by one, the others still held and
//!   counted (`OrderBrokerSimulator::release_held`), as live's held releases are.
//!
//! **The core's order.** Live's drain judges a hook's buffered verbs after the hook, lane by lane: its plain orders
//! (an exit leg, a close order and a close from a fill are plain orders there), then its order lists, then its
//! modifies, each in the order sent, its cancels and size-only decreases counted done first. A capped bar run's
//! decision hook ([`OrderBrokerSimulator::hook_now`]: `on_bar`, `on_bar_step`) does the same here: a plain order is
//! judged at its call, a list and a modify (but a size-only decrease) wait in [`OrderBrokerSimulator::hook_verbs`]
//! with their ids minted, and wait no further than the next verb the cap judges from another hook or none, a cancel
//! or modify of a leg such a list holds, or the step's AFTER point, judged at its close (`StrategyEngine::step_rare`,
//! [`OrderBrokerSimulator::judge_now`]), where [`OrderBrokerSimulator::drain_hook_verbs`] sends the lists, then the
//! modifies, under the hook's mount. An uncapped run never holds one.
//!
//! Cold: the cap's (`OrderBrokerSimulator::leverage_refusal_capped`), allocated per judged verb; an uncapped run
//! never reaches it.
//!
//! shortcut: a plain order sent before a cancel or a size-only decrease of the same hook is judged before it lands;
//! every hook but a bar run's decision (a fill's, an order end's, a status tell, `on_start`, `on_stop`, the tick
//! lane's) and every inherent verb judges each verb at its call; a mount's `on_bar` and `on_bar_step` of one step on
//! its last slot are one hook; a cancel or modify of a leg a waiting list holds sends the hook's waiting verbs at
//! once; a read sees a waiting verb unsent until it is sent. Upgrade when a capped run meets one.
//!
//! shortcut: in a portfolio run an UNCAPPED sibling mount's verbs never send a capped mount's waiting list or modify
//! (only a capped verb, a cancel or modify of its leg, or the AFTER point does), so the sibling's orders meet the
//! account's gates (`RiskGate`, cash, open-position caps) and take their place in `pending` first, where the core
//! drains each mount's callback before the next mount's. Upgrade when a portfolio run mixes capped and uncapped mounts
//! near an armed account limit: send stale verbs at each mount switch in `StrategyEngineMounts::on_bar`, measured on
//! folio-sim.

use vike_fills::latency::LatencyModelInFlightAction as InFlight;
use vike_model::{OrderKind, OrderListLeg, OrderResting, OrderStrategyId, SymbolId};
use vike_risk::{MountLeverageLeg, MountLeverageRow};

use super::state::OrderBrokerSimulator;
use super::traits::{as_sent, limit_and_trigger};

/// The hook a waiting verb came from: its mount, its dispatching slot and its step.
type HookToken = (usize, usize, usize);

/// One verb of a capped bar hook waiting for the hook's end ([`OrderBrokerSimulator::hook_verbs`]).
pub(crate) struct HookVerb {
    hook: HookToken,
    verb: HookVerbKind,
}

/// What waits: an order list or a modify, as the strategy sent it.
pub(super) enum HookVerbKind {
    /// `OrderBroker::place_group`'s list, its ids minted at the call.
    List { symbol: SymbolId, legs: Vec<(String, OrderListLeg)>, ids: Vec<OrderStrategyId> },
    /// `OrderBroker::modify`'s terms, of an order filed at the call (`filed`) or of a leg of a waiting list.
    Modify { order: OrderStrategyId, terms: (Option<f64>, Option<f64>, Option<f64>), filed: bool },
}

/// The resting order `o` as the cap counts it: what is still to fill (`size`) at its own price, the one valuation
/// (`vike_risk::mount_leverage_resting_leg`) of its limit and trigger as an order request states them
/// (`limit_and_trigger`), a discretionary limit at its worst; a trailing order at its stop level NOW, the live
/// core's arm rule (none before it activates: at the mark).
pub(super) fn resting_leg(o: &OrderResting) -> MountLeverageLeg {
    let trailing = matches!(
        o.kind,
        OrderKind::Trailing | OrderKind::TrailingLimit | OrderKind::TrailingTakeProfit
    );
    let terms = match o.extreme {
        Some(extreme) if trailing && (o.trail.is_some() || o.trail_percent.is_some()) => {
            (None, Some(extreme + f64::from(o.side) * o.trail_distance(extreme)))
        }
        _ => limit_and_trigger(o),
    };
    vike_risk::mount_leverage_resting_leg(o.side, o.size, terms, o.discretionary_amount)
}

impl OrderBrokerSimulator {
    /// The current mount's row of slot `si` as the cap reads it: its attributed position in a portfolio run, the
    /// account's in a plain one, at the slot's price and contract value, nothing resting on it yet.
    pub(super) fn leverage_row(&self, si: usize) -> MountLeverageRow<usize> {
        let (size, average_price) = match self.mounts.get(self.mount) {
            Some(m) => (m.row(si).size, m.row(si).average_price),
            None => (self.symbol[si].pos.size, self.symbol[si].pos.average_price),
        };
        let (price, value) = (Some(self.symbol[si].price), self.value_of_index(si));
        MountLeverageRow { key: si, size, average_price, price, value, resting: Vec::new() }
    }

    /// **The current mount's RESTING orders onto `rows`** (this module's doc), each on its slot's row (a row the
    /// mount holds nothing of added at its mark), the orders `own` names left out.
    pub(super) fn leverage_resting(&self, rows: &mut Vec<MountLeverageRow<usize>>, own: &[u64]) {
        let mine = |qid: u64| Self::mount_of(qid) == self.mount && !own.contains(&qid);
        let flight: Vec<&InFlight> =
            self.latency.iter().flat_map(|g| g.queue.iter().map(|f| &f.action)).collect();
        // each leg placed: its row, its index there, its queue id (a list leg's links are read off the book by it)
        let mut placed: Vec<(usize, usize, u64)> = Vec::new();
        let mut place = |rows: &mut Vec<MountLeverageRow<usize>>, si, leg, qid| {
            let n = match rows.iter().position(|r| r.key == si) {
                Some(n) => n,
                None => {
                    rows.push(self.leverage_row(si));
                    rows.len() - 1
                }
            };
            rows[n].resting.push(leg);
            placed.push((n, rows[n].resting.len() - 1, qid));
        };
        for si in 0..self.symbols.len() {
            let st = &self.symbol[si];
            // each order with the in-flight actions sent after it: all of them for one resting
            let pushed = flight.iter().enumerate().filter_map(|(k, a)| match a {
                InFlight::Push { si: s, order } if *s == si => Some((order, k + 1)),
                _ => None,
            });
            let orders = st.pending.iter().map(|o| (o, 0)).chain(pushed);
            for (o, after) in orders.filter(|(o, _)| mine(o.qid)) {
                let mass = !self.is_quote(si, o.qid);
                if let Some(o) =
                    as_sent(flight[after..].iter().copied(), si, o.qid, Some(o.clone()), mass)
                {
                    place(rows, si, resting_leg(&o), o.qid);
                }
            }
            for h in st.held.iter().filter(|h| mine(h.order.qid)) {
                place(rows, si, resting_leg(&h.order), h.order.qid);
            }
        }
        for (si, o) in self.parked_orders().filter(|(_, o)| mine(o.qid)) {
            place(rows, si, resting_leg(o), o.qid);
        }
        for (si, leg) in self.emulated_unsent() {
            place(rows, si, leg, 0);
        }
        for (si, leg) in self.combo_resting_legs(self.mount) {
            place(rows, si, leg, 0);
        }
        // the links, by index within each row, off the order lists' book (an OTO parent an earlier leg)
        for &(row, at, qid) in &placed {
            let index = |q: u64| placed.iter().find(|p| p.0 == row && p.2 == q).map(|p| p.1);
            let Some((parent, linked)) = self.list_links(qid, index) else { continue };
            let leg = &mut rows[row].resting[at];
            leg.parent = parent.filter(|&p| p < at);
            leg.linked = linked;
        }
    }

    /// The bar hook under way whose lists and modifies wait for its end (the module doc's "The core's order"), or
    /// `None`: a bar run's decision (`deciding`, no fill under delivery), never an emulated law's drive.
    fn hook_now(&self) -> Option<HookToken> {
        let deciding = self.deciding && self.in_bar.delivering().is_none() && !self.leverage_judged;
        deciding.then_some((self.mount, self.dispatching_slot, self.step))
    }

    /// The capped hook under way that holds its lists and modifies, or `None` (each judged at its call), any verbs
    /// another hook left waiting sent first. Cold: a capped run's list or modify alone comes here.
    #[cold]
    #[inline(never)]
    pub(super) fn hook_holding(&mut self) -> Option<HookToken> {
        // an emulated law's verb (the cap off) sends nothing waiting: sent now, it would pass unjudged
        if self.leverage_judged {
            return None;
        }
        self.drain_stale_hook_verbs();
        self.hook_now()
    }

    /// Hold `verb` of hook `hook` for the hook's end ([`Self::drain_hook_verbs`], at the step's AFTER point at the
    /// latest).
    pub(super) fn hold_hook_verb(&mut self, hook: HookToken, verb: HookVerbKind) {
        self.hook_verbs.push(HookVerb { hook, verb });
        self.after_step |= Self::AFTER_STEP_HOOK_VERBS;
    }

    /// Whether the modify of `order` to `terms` waits for its hook's end: `Some(filed)` for one of an order filed now
    /// (`true`) or not (`false`: a leg of a list waiting before it, or an id naming no order, denied after the hook's
    /// lists as live's drain denies it); `None`, judged at its call, for a size-only decrease (live counts it done
    /// first).
    pub(super) fn holds_modify(
        &self,
        order: OrderStrategyId,
        (qty, price, trigger): (Option<f64>, Option<f64>, Option<f64>),
    ) -> Option<bool> {
        let Some(&(si, qid)) = self.order_ids.get(&self.key_of(order)) else { return Some(false) };
        let left = self.seam_order_out(si, qid).map_or(0.0, |o| o.size);
        let decrease = price.is_none() && trigger.is_none() && qty.is_some_and(|q| q < left);
        (!decrease).then_some(true)
    }

    /// **Send the waiting hook's verbs now**, in the live core's order: its lists, then its modifies, each in the
    /// order sent, under the mount and slot that sent them. A modify of an order filed at its call and gone since
    /// ended in that hook (its cancel): live sends the modify before the cancel, and the strategy hears the cancel.
    #[cold]
    #[inline(never)]
    pub(crate) fn drain_hook_verbs(&mut self) {
        self.after_step &= !Self::AFTER_STEP_HOOK_VERBS;
        let verbs = std::mem::take(&mut self.hook_verbs);
        let Some(&HookVerb { hook: (mount, slot, _), .. }) = verbs.first() else { return };
        let outer = (
            std::mem::replace(&mut self.mount, mount),
            std::mem::replace(&mut self.dispatching_slot, slot),
            self.gate_denial.take(),
        );
        let (lists, modifies): (Vec<HookVerb>, Vec<HookVerb>) =
            verbs.into_iter().partition(|v| matches!(v.verb, HookVerbKind::List { .. }));
        for v in lists.into_iter().chain(modifies) {
            match v.verb {
                HookVerbKind::List { symbol, legs, ids } => {
                    self.place_group_ids(symbol, legs, &ids)
                }
                HookVerbKind::Modify { order, terms: (qty, price, trigger), filed } => {
                    if !filed || self.order_ids.contains_key(&self.key_of(order)) {
                        self.modify_now(order, qty, price, trigger);
                    }
                }
            }
        }
        (self.mount, self.dispatching_slot, self.gate_denial) = outer;
    }

    /// [`Self::drain_hook_verbs`] when the verbs waiting came from another hook than the one under way, or none.
    pub(super) fn drain_stale_hook_verbs(&mut self) {
        if self.hook_verbs.first().is_some_and(|v| Some(v.hook) != self.hook_now()) {
            self.drain_hook_verbs();
        }
    }

    /// The order `key` names, `(slot, queue id)`; a leg of a list waiting for its hook's end is sent first (live's
    /// drain sends lists before the cancels and modifies that name their legs).
    #[inline]
    pub(super) fn filed_order(&mut self, key: OrderStrategyId) -> Option<(usize, u64)> {
        match self.order_ids.get(&key) {
            Some(&filed) => Some(filed),
            None => self.filed_after_hook_verbs(key),
        }
    }

    /// [`Self::filed_order`] of a key no order is filed under: the waiting verbs sent first only when a waiting list's
    /// legs hold it (a dead id sends nothing early).
    #[cold]
    #[inline(never)]
    fn filed_after_hook_verbs(&mut self, key: OrderStrategyId) -> Option<(usize, u64)> {
        let plain = self.mounts.is_empty();
        let holds = |v: &HookVerb| match &v.verb {
            HookVerbKind::List { ids, .. } => ids
                .iter()
                .any(|&id| key == if plain { id } else { Self::mount_key(v.hook.0, Some(id)) }),
            HookVerbKind::Modify { .. } => false,
        };
        if !self.hook_verbs.iter().any(holds) {
            return None;
        }
        self.drain_hook_verbs();
        self.order_ids.get(&key).copied()
    }
}
