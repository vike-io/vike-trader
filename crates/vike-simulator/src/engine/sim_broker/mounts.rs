//! The MOUNT table of a portfolio run (`StrategyEngine::new_mounted`): several strategy files over this
//! one broker, each hearing its own bars, fills and order ends, as the live drain runs several mounts
//! over one account (`vike_core`'s `drive_strategy`).
//!
//! - **Empty on every other run.** `StrategyEngine::new` and `new_shared` never fill
//!   `OrderBrokerSimulator::mounts`, so every branch below tests `is_empty` first and a plain run is
//!   byte-identical.
//! - **The mount rides the order's identity.** `OrderBrokerSimulator::next_queue_id` stamps the current
//!   mount into bits 40.. of `OrderResting::qid` (mount 0, and every plain run, add nothing), a group
//!   leg's too (`GROUP_QUEUE_ID + (mount << 40) + n`), and `push_pending` mints any unstamped order of a
//!   mounted run, so every fill names the mount that placed its order (`OrderBrokerSimulator::mount_of`).
//!   Nothing in `vike-model` changes: `qid` is `#[serde(skip)]`.
//! - **An id is the mount's own.** Each mount mints its ids through its own counter
//!   (`OrderBrokerSimulator::strategy_ids`, decision 0313), so two mounts hand out the same numbers; inside the
//!   broker an id is KEYED with its mount at the seam's entry (`OrderBrokerSimulator::key_of`: the mount and the
//!   id packed in one integer, `MOUNT_KEY` set), so the pair (mount, id) names one order and a mount's
//!   `cancel(id)` reaches its own order and no sibling's. An order of the mount that no id names (an inherent
//!   verb's, the latch's flatten) fills under the mount's key with no id (`OrderBrokerSimulator::mount_key`), so
//!   its fill still reaches the mount's book. The composite (`crate::mounted`) takes the id back out
//!   (`OrderBrokerSimulator::split_key`) before any strategy hears it, and no key reaches `dropped`, the record or
//!   the ledger log.
//! - **Reads and verbs are the mount's.** `""` names the mount's own slot (`OrderBrokerSimulator::own_slot`),
//!   an order on a symbol the mount does not trade is refused by name (`OrderBrokerSimulator::order_si`),
//!   `OrderBroker::symbols` answers the mount's names and an index read maps through
//!   `OrderBrokerSimulator::slot_of`. A read by NAME stays an account read; live's `position()` is the mount's
//!   own share (its ledger row), so two mounts on ONE symbol read different numbers here and live, a named parity
//!   gap the core is right in (owner, 2026-11-27; not built here, owner, 2026-12-21).
//!   `OrderBroker::closed_trades` is the mount's own ledger, as live's mount's is.
//! - **A mount's book is its attributed fills.** Each fill a mount's order made folds, as booked, into the
//!   mount's row of its slot by the live ledger's ONE fold (`vike_execution::MountAttribution::fold_fill`)
//!   and into the mount's closed-trade ledger (`OrderBrokerSimulator::attribute_fill`, before the strategy
//!   hears the fill, and before an OTO child the fill arms is judged on the book); the rows are valued by
//!   the live ledger's law (`MountAttribution::valued_at`) at each
//!   slot's price, summed in cross-section order (`OrderBrokerSimulator::mount_valuation`), and sampled
//!   into the mount's PnL curve beside every equity point. The account nets the mounts, as live's does;
//!   a fill no mount minted (a liquidation, a settlement) moves the account alone.
//! - **A mount's budget is judged as live judges it.** Its leverage cap refuses an opening order past it
//!   on its own book, the order netted into its own row and a covered reduce of that row passing
//!   (`OrderBrokerSimulator::leverage_refusal`, `vike_risk::judge_mount_leverage`, beside the mount's own
//!   resting orders and its hook's earlier verbs, as live's core counts them, decision 0249's amendment of
//!   2026-12-19); its loss
//!   and notional arms are swept
//!   once a bar, after the margin call and before any strategy steps, by the one breach rule
//!   (`vike_risk::budget::breached`, `OrderBrokerSimulator::sweep_mount_budgets`), and a
//!   breach latches the mount alone while its siblings trade on. The latch takes the mount out of `Active`, so its
//!   not-active policy answers it through the one decision live asks (`vike_risk::not_active_policy_actions`,
//!   the account's status before against it folded with the latch): the latch's own cancel is wider than `pause`'s,
//!   and under `stop` the mount is stopped after the step it latched in has fanned out its every slot
//!   (`OrderBrokerSimulatorMount::stop_due`, which `crate::mounted` carries out: `on_stop` once, no hook after it), as
//!   live stops it at the boundary after the batch it latched in.

use std::collections::BTreeSet;

use vike_execution::MountAttribution;
use vike_math::summation::CompensatedSum;
use vike_model::MountBudget;
use vike_model::{
    Fill, MountLossAction, OrderKind, OrderResting, OrderStrategyId, OrderStrategyIds,
    RefusalBacktestOrder, SymbolId,
};
use vike_trade_ledger::TradeClosedLedger;

use super::state::OrderBrokerSimulator;
use crate::refusals::drop_order;

/// The bit the mount starts at in an order's `qid` and in a keyed id: 2^40 orders a run (2^40 ids a mount),
/// 2^22 mounts.
const MOUNT_SHIFT: u32 = 40;
/// The bit a keyed id carries (`OrderBrokerSimulator::key_of`): set on every key of a portfolio run, so mount 0's
/// key differs from its plain id, and a key with no id (`OrderBrokerSimulator::mount_key`) is still no zero.
const MOUNT_KEY: u64 = 1 << 63;

/// One mount of a portfolio run, as the broker keeps it.
pub(crate) struct OrderBrokerSimulatorMount {
    /// The run's symbols the mount trades, its own first: what `OrderBroker::symbols` answers it.
    pub(crate) names: Vec<String>,
    /// Each of `names`' run slot.
    pub(crate) slots: Vec<usize>,
    /// Per run slot: whether the mount trades it (hears its bars, may place on it).
    pub(crate) hears: Vec<bool>,
    /// The budget the live mount states.
    pub(crate) budget: Option<MountBudget>,
    /// Per run slot: the mount's attributed position and PnL there (`legs` empty: a slot is one
    /// instrument of the run's one account). Empty until the mount's first fill builds every slot's
    /// ([`Self::first_fill_row`]), so it holds none or all: the valuation walk skips a mount with none, and a
    /// cold reader reads through [`Self::row`], which answers an absent slot with the flat row a fill would
    /// have started from.
    pub(crate) rows: Vec<MountAttribution>,
    /// The mount's own closed-trade ledger, configured as the account's.
    pub(crate) closed: TradeClosedLedger,
    /// The mount's realized net plus unrealized PnL at each equity point of the run.
    pub(crate) curve: Vec<f64>,
    /// When the mount's loss budget latched it, if it did.
    pub(crate) latched_at: Option<i64>,
    /// The keys of the orders its latch cancelled at once ([`OrderBrokerSimulator::latch_mount`]): live's core still holds
    /// those orders until it delivers their `Canceled`, which on the bar lane is after the latching bar's `on_bar` and
    /// after a not-active policy's `on_stop`, so a modify of one is the latch's to refuse, not `NoSuchOrder`'s, until
    /// the step's end ([`OrderBrokerSimulator::latch_cancelled`]; [`OrderBrokerSimulator::retire_latch_keys`] empties it).
    pub(crate) latch_cancelled: BTreeSet<OrderStrategyId>,
    /// The keys of [`Self::latch_cancelled`] whose `Canceled` the strategy has been handed (`OrderBrokerSimulator::hear_latch_end`,
    /// by the composite, which is armed for a latched mount that hears order events alone): live retires an id before the
    /// hook of its end runs, so a modify from that hook is `NoSuchOrder`'s. Read only while the broker is not deciding and
    /// the mount is not stopped (`OrderBrokerSimulator::latch_cancelled`): the simulator hands the latch's ends out before
    /// the step's `on_bar`, where live delivers them after it, and `on_bar` is a decision; and before a not-active
    /// policy's `on_stop`, which live runs first. Emptied with [`Self::latch_cancelled`].
    pub(crate) latch_heard: BTreeSet<OrderStrategyId>,
    /// The opening orders its leverage cap refused.
    pub(crate) leverage_refusals: usize,
    /// Its not-active policy `stop` answered its latch: the composite stops it after the current hook's fan-out
    /// (`crate::mounted`), which clears this and sets [`Self::stopped`].
    pub(crate) stop_due: bool,
    /// Stopped by its not-active policy: it heard `on_stop` and hears no hook after it.
    pub(crate) stopped: bool,
}

/// The row of a slot a mount holds nothing on yet (`MountAttribution::default()`, as a `static`: a mount that never
/// fills allocates no rows and a reader borrows this one).
static NO_FILL_YET: MountAttribution = MountAttribution {
    size: 0.0,
    average_price: 0.0,
    realized_pnl: 0.0,
    commissions_paid: 0.0,
    legs: Vec::new(),
};

impl OrderBrokerSimulatorMount {
    /// The mount's row of run slot `si`: [`NO_FILL_YET`] before its first fill allocated them.
    #[inline]
    pub(crate) fn row(&self, si: usize) -> &MountAttribution {
        self.rows.get(si).unwrap_or(&NO_FILL_YET)
    }

    /// The mount's first fill: every run slot's row built flat (`hears` has one entry a slot), and slot `si`'s
    /// handed back. Out of line, once a mount, so a fill's hot path is its row read's bounds check alone.
    #[cold]
    #[inline(never)]
    fn first_fill_row(&mut self, si: usize) -> &mut MountAttribution {
        self.rows = vec![MountAttribution::default(); self.hears.len()];
        &mut self.rows[si]
    }
}

impl OrderBrokerSimulator {
    /// Fill the mount table: each mount's run symbols (its own first) and budget, in mount order.
    /// The LAST line of defence (the harness refuses in words first): no mount, a mount with no
    /// symbol, a symbol that is no slot of the run, more mounts than a `qid` holds.
    pub(crate) fn install_mounts(&mut self, mounts: Vec<(Vec<String>, Option<MountBudget>)>) {
        assert!(!mounts.is_empty(), "a portfolio run mounts at least one strategy");
        assert!(mounts.len() < 1 << 22, "a portfolio run holds fewer than 2^22 mounts");
        // each mount mints its own ids from 1 (decision 0313)
        self.strategy_ids = vec![OrderStrategyIds::default(); mounts.len()];
        for (names, budget) in mounts {
            assert!(!names.is_empty(), "a mount trades at least its own symbol");
            let slot = |s: &String| {
                self.symbols
                    .iter()
                    .position(|x| x == s)
                    .unwrap_or_else(|| panic!("mounted symbol {s:?} is no slot of the run"))
            };
            let slots: Vec<usize> = names.iter().map(slot).collect();
            let mut hears = vec![false; self.symbols.len()];
            for &si in &slots {
                hears[si] = true;
            }
            self.mounts.push(OrderBrokerSimulatorMount {
                names,
                slots,
                hears,
                budget,
                // allocated at the mount's first fill: a portfolio's mostly idle mounts keep none
                rows: Vec::new(),
                // the account's ledger before its first fill: the same options and account terms
                closed: self.closed_trades.clone(),
                curve: Vec::with_capacity(self.n),
                latched_at: None,
                latch_cancelled: BTreeSet::new(),
                latch_heard: BTreeSet::new(),
                leverage_refusals: 0,
                stop_due: false,
                stopped: false,
            });
        }
    }

    /// A fill of the order the mount its key names placed, as the account booked it: into that mount's
    /// row of its slot (`MountAttribution::fold_fill`, the live ledger's fold) and its closed-trade
    /// ledger, at the slot's contract value and the bar the account's ledger books it in. A fill no
    /// mount minted (no key) is no mount's. Before the strategy hears the fill
    /// (`StrategyEngine::fire_on_fill`), so its reads already hold it.
    /// A run holding a lot ([`Self::lot_held`]) folds the same body with the row put on it, out of line.
    pub(crate) fn attribute_fill(&mut self, fill: &Fill) {
        if self.mounts.is_empty() {
            return;
        }
        if self.lot_held {
            return self.attribute_fill_held(fill);
        }
        self.attribute_fill_as::<false>(fill);
    }

    /// [`Self::attribute_fill`] in a run holding a lot.
    #[cold]
    #[inline(never)]
    fn attribute_fill_held(&mut self, fill: &Fill) {
        self.attribute_fill_as::<true>(fill);
    }

    /// The one body of [`Self::attribute_fill`]. `ON_LOT`: the run holds a lot, and the row is put on the symbol's
    /// ([`Self::held_lot`]) after its fold, as the account's fold put the position (`Self::fold_fill`). A compile-time
    /// word, not a flag: a run with none folds `attribute_fill_as::<false>`, the attribution as it was (each instance
    /// has its one caller).
    #[inline]
    fn attribute_fill_as<const ON_LOT: bool>(&mut self, fill: &Fill) {
        let Some((m, _)) = fill.order_strategy_id.and_then(Self::split_key) else { return };
        // the first slot of the fill's symbol: by the handle a slot's fold kept (`Self::symbol_key`, one pointer
        // compared), by its text only while a slot has none
        let keys = &self.symbol_keys;
        let first = self.symbols.iter().enumerate().position(|(i, s)| match keys.get(i) {
            Some(Some(key)) => *key == fill.symbol,
            _ => *s == fill.symbol,
        });
        let Some(si) = first else { return };
        let value = self.value_of_index(si);
        let bar = self.fill_bar(si, fill.timestamp);
        let lot = if ON_LOT { self.held_lot(si) } else { None };
        let mount = &mut self.mounts[m];
        // the row read's bounds check is the first-fill test: no extra test on any later fill
        let row = match mount.rows.get_mut(si) {
            Some(row) => row,
            None => mount.first_fill_row(si),
        };
        row.fold_fill(fill.side, fill.size, fill.price, value, fill.commission);
        if let Some(lot) = lot {
            row.put_on_lot(lot);
        }
        mount.closed.apply(fill, "", bar, value, 1.0);
    }

    /// `symbols[si]` interned, on the slot's first fill or a tick run's start (`OrderBrokerSimulator::symbol_keys`): a
    /// fill's typed symbol, so a fill interns no text.
    pub(crate) fn symbol_key(&mut self, si: usize) -> vike_marketdata::Symbol {
        if self.symbol_keys.len() <= si {
            self.symbol_keys.resize(self.symbols.len(), None);
        }
        *self.symbol_keys[si].get_or_insert_with(|| vike_marketdata::Symbol::new(&self.symbols[si]))
    }

    /// `symbols[si]`'s handle read without `&mut`: the kept one ([`Self::symbol_key`]; an armed gate's symbols are all
    /// kept from construction, so the gate's per-symbol reads intern nothing), else interned now.
    pub(crate) fn symbol_of(&self, si: usize) -> vike_marketdata::Symbol {
        let kept = self.symbol_keys.get(si).copied().flatten();
        kept.unwrap_or_else(|| vike_marketdata::Symbol::new(&self.symbols[si]))
    }

    /// `(realized net of fees, unrealized, gross notional)` of mount `m`'s book now: each of its rows
    /// valued at its slot's price and contract value by the live ledger's law
    /// (`MountAttribution::valued_at`), each figure summed by `compensated_sum`'s rule in cross-section
    /// order. A mount with no fill yet holds no rows and reads `(0.0, 0.0, 0.0)`, the sums of its flat rows.
    pub(crate) fn mount_valuation(&self, m: usize) -> (f64, f64, f64) {
        let mount = &self.mounts[m];
        let [mut realized, mut unrealized, mut notional] = [CompensatedSum::default(); 3];
        for &si in self.cross_section().iter().filter(|&&si| mount.hears[si]) {
            // no rows (no fill yet): each flat row would add an exact 0.0 to an untouched sum, which leaves it 0.0
            let Some(row) = mount.rows.get(si) else { continue };
            let price = self.symbol[si].price;
            let (r, u, g) = row.valued_at(price, self.value_of_index(si));
            realized.add(r);
            unrealized.add(u);
            notional.add(g);
        }
        (realized.total(), unrealized.total(), notional.total())
    }

    /// Each mount's PnL beside the equity point just taken, or in place of the last one when the run
    /// re-points its curve's last point (an end-of-run settlement). No-op on a plain run.
    pub(crate) fn sample_mount_curves(&mut self, repoint_last: bool) {
        for m in 0..self.mounts.len() {
            let (realized, unrealized, _) = self.mount_valuation(m);
            let curve = &mut self.mounts[m].curve;
            match curve.last_mut() {
                Some(last) if repoint_last => *last = realized + unrealized,
                _ => curve.push(realized + unrealized),
            }
        }
    }

    /// The live budget sweep (`vike_core`'s `sweep_mount_budgets_in`), once a bar after the margin call
    /// and before any strategy steps, not warmup-gated: each mount whose budget arms a latch and is not
    /// latched yet latches when, at this close, its loss (`-(realized net + unrealized)`, counted from
    /// nothing) or its gross notional breaches it (`vike_risk::budget::breached`, the one rule). No-op on a
    /// plain run.
    pub(crate) fn sweep_mount_budgets(&mut self) {
        for m in 0..self.mounts.len() {
            let mount = &self.mounts[m];
            let armed =
                |b: &MountBudget| mount.latched_at.is_none() && vike_risk::budget::is_active(b);
            let Some(budget) = mount.budget.filter(armed) else { continue };
            let (realized, unrealized, notional) = self.mount_valuation(m);
            if vike_risk::budget::breached(&budget, -(realized + unrealized), notional) {
                self.latch_mount(m, budget.loss_action);
            }
        }
    }

    /// Latch mount `m`: its orders cancelled (one placed through the seam heard, `Canceled` as
    /// `OrderBrokerSimulator::cancel_queue_id` ends it; an inherent verb's off the book, a held one too), and with `Flatten` one
    /// reduce-only market order per row it holds, under the mount, which fills at the next open into its
    /// book; then `latched_at` now. From then on its new orders are refused (`Self::latched_drop`).
    ///
    /// shortcut: one flatten, never offered again (live offers it at every sweep until the mount is
    /// flat), and an OTO child an inherent verb parked stays parked; upgrade when a flatten can
    /// end short of flat in a run that matters.
    fn latch_mount(&mut self, m: usize, action: MountLossAction) {
        let own = |(&key, &(si, qid)): (&OrderStrategyId, &(usize, u64))| {
            let owner = Self::split_key(key).map(|(owner, _)| owner);
            (owner == Some(m)).then_some((key, si, qid))
        };
        let filed: Vec<(OrderStrategyId, usize, u64)> =
            self.order_ids.iter().filter_map(own).collect();
        for &(key, si, qid) in &filed {
            // only an order the cancel ENDS: one that filled in this very bar rests nowhere, and live has retired its id
            let rests = self.leg_rests(si, qid);
            self.cancel_queue_id(si, qid);
            if rests {
                self.mounts[m].latch_cancelled.insert(key);
            }
        }
        for st in &mut self.symbol {
            st.pending.retain(|o| Self::mount_of(o.qid) != m);
            // a held order is an inherent verb's and carries no key, so no modify names it, on either engine
            // (`crates/vike-simulator/tests/parity/modify_refusal_order_parity.rs`'s `Asked::PriceOfHeld`)
            st.held.retain(|h| Self::mount_of(h.order.qid) != m);
        }
        if action == MountLossAction::Flatten {
            let hook = std::mem::replace(&mut self.mount, m);
            for si in 0..self.symbols.len() {
                let size = self.mounts[m].row(si).size;
                if size != 0.0 {
                    let side = vike_model::closing_side(size);
                    let mut o = OrderResting::new(OrderKind::Market, side, size.abs());
                    o.reduce_only = true;
                    self.push_pending(si, o);
                }
            }
            self.mount = hook;
        }
        self.mounts[m].latched_at = Some(self.now);
        self.latch_tell_pending = true;
        self.after_step |= Self::AFTER_STEP_LATCH;
        // The latch takes the mount out of `Active`: its policy answers as live's does (the module doc).
        let before = self.trading_status;
        let latch = vike_model::TradingStatus::caused(
            None,
            vike_model::TradingStatusCause::MountBudgetLatch,
            self.now,
        );
        let actions = vike_risk::not_active_policy_actions(
            &before,
            &before.fold(latch),
            self.not_active_policy,
        );
        self.mounts[m].stop_due = actions.stop_mount;
    }

    /// Whether the current mount is latched (`Self::latch_mount`): then its new order on `symbol` of
    /// `qty` is refused, as the live drain refuses a latched mount's every order but a cancel (decision 0305):
    /// each of its `keys` hears a `Denied` in the typed denial's word (`vike_model::RefusalOrderDenial::MountBudgetLatch`,
    /// the live refusal's), and one row lands in `dropped`. `false` on a plain run.
    ///
    /// The test inline, the refusal out of line: `place_keyed` and `place_group_ids` both call it, and a body inlined
    /// into neither cost every order of a plain run a call (F0 +27 instr/order, 2026-12-21). The keys by value, never
    /// a slice: `place_keyed`'s `&[key]` stored its key on every order of a plain run (F0 `xv-sim`, 2026-12-22).
    #[inline]
    pub(super) fn latched_drop(
        &mut self,
        symbol: SymbolId,
        keys: impl IntoIterator<Item = OrderStrategyId>,
        qty: f64,
    ) -> bool {
        if self.mounts.get(self.mount).is_none_or(|m| m.latched_at.is_none()) {
            return false;
        }
        self.latched_refusal(symbol, keys, qty)
    }

    /// [`Self::latched_drop`]'s refusal of a latched mount's new order.
    #[cold]
    #[inline(never)]
    fn latched_refusal(
        &mut self,
        symbol: SymbolId,
        keys: impl IntoIterator<Item = OrderStrategyId>,
        qty: f64,
    ) -> bool {
        for key in keys {
            self.refused(key, vike_model::RefusalOrderDenial::MountBudgetLatch);
        }
        let symbol = self.id_text(symbol);
        drop_order!(self, &symbol, &RefusalBacktestOrder::MountLatched, qty, 0.0);
        true
    }

    /// Whether the current mount is latched: then its modify of the order `key` names (to `qty`, when it names
    /// one) is refused, as live's drain refuses a latched mount's every modify (`vike_core`'s
    /// `latch_refuses_modify`): the strategy hears `ModifyDenied` in `vike_model::RefusalOrderDenial::MountBudgetLatch`'s
    /// word and one row lands in `dropped`. Asked of an id that names an order live still holds (`modify_now`'s
    /// dispatch: one a book files, one the latch just cancelled), as live's drain asks it after its `NoSuchOrder`.
    /// `false` on a plain run.
    ///
    /// The test inline, the refusal out of line, as [`Self::latched_drop`] has it.
    #[inline]
    pub(super) fn latched_modify(&mut self, key: OrderStrategyId, qty: Option<f64>) -> bool {
        if self.mounts.get(self.mount).is_none_or(|m| m.latched_at.is_none()) {
            return false;
        }
        self.latched_modify_refusal(key, qty)
    }

    /// [`Self::latched_modify`]'s answer for a latched mount: always `true`.
    #[cold]
    #[inline(never)]
    fn latched_modify_refusal(&mut self, key: OrderStrategyId, qty: Option<f64>) -> bool {
        let filed = self.order_ids.get(&key).copied();
        // An order that rests nowhere (it filled in the bar that latched the mount, its end not handed out yet) is one
        // live has retired the id of: `NoSuchOrder`, as for an id naming none. Not while a fill is delivered: an order
        // triggered beside it rests nowhere yet and its own fill is still to come (`forget_ended_orders`).
        if let Some((si, qid)) = filed
            && !self.leg_lives(si, qid)
            && self.in_bar.delivering().is_none()
        {
            self.deny_no_such_order(key);
            return true;
        }
        let si = filed.map_or_else(|| self.own_slot(), |(si, _)| si);
        let (why, size) = (RefusalBacktestOrder::MountLatched, qty.unwrap_or(0.0));
        drop_order!(self, &self.symbols[si], &why, size, 0.0);
        let denial = vike_model::RefusalOrderDenial::MountBudgetLatch;
        let kind = vike_model::OrderEventKind::ModifyDenied {
            error: vike_errors::NestedError::new(denial.error_code()),
            denial,
        };
        self.refused_modify(key, kind);
        true
    }

    /// Whether the current mount's latch cancelled the order `key` names ([`OrderBrokerSimulatorMount::latch_cancelled`])
    /// in THIS step and live's core still holds it: no book files it any more, where live holds it until it delivers
    /// its `Canceled`, which it does after the step's `on_bar` and after a not-active policy's stop (the mount's
    /// `on_stop` is asked first). The step is the clock: `latched_at` is the step's open, the clock a latched mount's
    /// `on_stop` hears its close (`crate::mounted`), and its end retires the keys ([`Self::retire_latch_keys`]), so
    /// the end of the run's `on_stop` finds none, whether or not the mount hears order events. Within the step the answer is the
    /// latch's from the tell, from `on_bar` (a decision, `Self::deciding`) and from a stopped mount's `on_stop`; a hook
    /// that is no decision hears a key `NoSuchOrder`'s once the end of that key was handed out
    /// ([`Self::hear_latch_end`]: its own end's hook, the ends after it in the batch).
    pub(super) fn latch_cancelled(&self, key: OrderStrategyId) -> bool {
        let latched_now = |m: &&OrderBrokerSimulatorMount| {
            m.latched_at.is_some_and(|at| at == self.now || self.inputs.close_of(at) == self.now)
        };
        let held = |m: &OrderBrokerSimulatorMount| {
            let live = self.deciding || m.stopped || !m.latch_heard.contains(&key);
            m.latch_cancelled.contains(&key) && live
        };
        self.mounts.get(self.mount).filter(latched_now).is_some_and(held)
    }

    /// The latching step is over: live's core has delivered the `Canceled` of the orders the latch cancelled, so no id
    /// names one, and a modify of one from any hook that follows (the end of the run's `on_stop`) is `NoSuchOrder`'s,
    /// a mount that hears order events and one that does not alike. Asked for by [`Self::after_step`]'s
    /// [`Self::AFTER_STEP_LATCH`] bit, which [`Self::latch_mount`] sets; out of line, once a latch.
    #[cold]
    #[inline(never)]
    pub(crate) fn retire_latch_keys(&mut self) {
        for m in &mut self.mounts {
            m.latch_cancelled.clear();
            m.latch_heard.clear();
        }
        self.after_step &= !Self::AFTER_STEP_LATCH;
    }

    /// The composite is about to hand mount `m`'s strategy the end of the order `key`: if the latch cancelled it, live
    /// has retired its id by now (see [`OrderBrokerSimulatorMount::latch_heard`]). Called for a LATCHED mount alone
    /// (`crate::mounted`'s `StrategyEngineMounts::on_trading_status` arms it at the tell, and its
    /// `on_order_event_aside` calls here), so no other run pays it, and out of line: `delivery.rs` is main's and the
    /// composite's hot `on_order_event` path is too.
    #[cold]
    #[inline(never)]
    pub(crate) fn hear_latch_end(&mut self, m: usize, key: OrderStrategyId) {
        if let Some(m) = self.mounts.get_mut(m)
            && m.latch_cancelled.contains(&key)
        {
            m.latch_heard.insert(key);
        }
    }

    /// Each mount's figures, in mount order (`crate::StrategyEngineMountReport`).
    pub(crate) fn mount_reports(&self) -> Vec<crate::StrategyEngineMountReport> {
        let report = |m: &OrderBrokerSimulatorMount| {
            let row = |(name, &si): (&String, &usize)| (name.clone(), m.row(si).clone());
            let closed = || m.closed.metrics(|symbol| self.ledger_mark(symbol));
            crate::StrategyEngineMountReport {
                rows: m.names.iter().zip(&m.slots).map(row).collect(),
                pnl_curve: m.curve.clone(),
                closed_trades: self.closed_trade_report().then(closed),
                latched_at: m.latched_at,
                leverage_refusals: m.leverage_refusals,
            }
        };
        self.mounts.iter().map(report).collect()
    }

    /// Mount `m`'s own trading status: the run's, folded with its budget latch once it latched (`Reducing`
    /// on `MountBudgetLatch` since `latched_at`), as live folds a mount's (`vike_core`'s `fold_mount`). The
    /// run's status on a plain run and for a mount that has not latched.
    pub(crate) fn mount_trading_status(&self, m: usize) -> vike_model::TradingStatus {
        let account = self.trading_status;
        match self.mounts.get(m).and_then(|mount| mount.latched_at) {
            Some(at) => {
                let cause = vike_model::TradingStatusCause::MountBudgetLatch;
                account.fold(vike_model::TradingStatus::caused(account.route(), cause, at))
            }
            None => account,
        }
    }

    /// Whether this is a portfolio run (`StrategyEngine::new_mounted`).
    #[inline]
    pub(crate) fn is_mounted(&self) -> bool {
        !self.mounts.is_empty()
    }

    /// The mount whose order `qid` is (`0` for every order of a plain run).
    #[inline]
    pub(crate) fn mount_of(qid: u64) -> usize {
        ((qid & !super::groups::GROUP_QUEUE_ID) >> MOUNT_SHIFT) as usize
    }

    /// The current mount's bits of a new `qid` (`0` for mount 0 and every plain run).
    #[inline]
    pub(crate) fn mount_bits(&self) -> u64 {
        (self.mount as u64) << MOUNT_SHIFT
    }

    /// The next id the current mount's strategy is handed (`vike_model::OrderStrategyIds::mint`): one above every
    /// id it used, whatever happens to the order next (a refused one is heard under it).
    pub(super) fn mint_id(&mut self) -> OrderStrategyId {
        self.strategy_ids[self.mount].mint()
    }

    /// The id `id` as the broker keys it (the module doc): itself on a plain run, else the current mount's key of
    /// it ([`Self::mount_key`]). An integer, so the broker compares no text.
    #[inline]
    pub(crate) fn key_of(&self, id: OrderStrategyId) -> OrderStrategyId {
        if self.mounts.is_empty() { id } else { Self::mount_key(self.mount, Some(id)) }
    }

    /// Mount `mount`'s key of `id`: the mount above bit 40, `MOUNT_KEY` set, and `None` for an order of the mount
    /// no id names (an inherent verb's, the latch's flatten), whose fill still reaches the mount's book.
    pub(crate) fn mount_key(mount: usize, id: Option<OrderStrategyId>) -> OrderStrategyId {
        let id = id.map_or(0, OrderStrategyId::get);
        debug_assert!(id < 1 << MOUNT_SHIFT, "a mount hands out fewer than 2^40 ids");
        let key = MOUNT_KEY | ((mount as u64) << MOUNT_SHIFT) | id;
        // a key carries MOUNT_KEY, so it is never zero; NEVER_MINTED (which names no order) is unreachable
        OrderStrategyId::new(key).unwrap_or(OrderStrategyId::NEVER_MINTED)
    }

    /// A key's mount and the id its strategy holds (`None` for an order of the mount no id names), `None` for an
    /// id no mount keyed (every id of a plain run).
    pub(crate) fn split_key(key: OrderStrategyId) -> Option<(usize, Option<OrderStrategyId>)> {
        let key = key.get();
        if key & MOUNT_KEY == 0 {
            return None;
        }
        let mount = ((key & !MOUNT_KEY) >> MOUNT_SHIFT) as usize;
        Some((mount, OrderStrategyId::new(key & ((1 << MOUNT_SHIFT) - 1))))
    }

    /// The slot `""` names: the current mount's own symbol, `HFT_SI` on a plain run.
    #[inline]
    pub(crate) fn own_slot(&self) -> usize {
        match self.mounts.get(self.mount) {
            Some(m) => m.slots[0],
            None => Self::HFT_SI,
        }
    }

    /// The current mount's symbol names, its own first, what a [`SymbolId`] indexes (`OrderBroker::symbols`); a
    /// plain run's, the run's.
    pub(super) fn universe_names(&self) -> &[String] {
        match self.mounts.get(self.mount) {
            Some(m) => &m.names,
            None => &self.symbols,
        }
    }

    /// The run slot of the current mount's symbol `index` (a [`SymbolId`]'s, [`Self::id_si`]); `index` itself
    /// on a plain run. An index outside the mount's list answers `usize::MAX`, which every read refuses
    /// as it refuses an index outside the run's.
    #[inline]
    pub(crate) fn slot_of(&self, index: usize) -> usize {
        match self.mounts.get(self.mount) {
            Some(m) => m.slots.get(index).copied().unwrap_or(usize::MAX),
            None => index,
        }
    }

    /// The slot an ORDER on the strategy's symbol `id` goes on: [`Self::id_si`]'s, unless the current mount does
    /// not trade it (`None`, refused).
    #[inline]
    pub(super) fn order_si_of(&self, id: SymbolId) -> Option<usize> {
        let si = self.id_si(id)?;
        self.mounts.get(self.mount).is_none_or(|m| m.hears[si]).then_some(si)
    }

    /// The slot a rebalance leg named `symbol` goes on: `seam_si`'s, unless the current mount does not trade
    /// that symbol (`None`, refused by name).
    pub(super) fn order_si(&self, symbol: &str) -> Option<usize> {
        let si = self.seam_si(symbol)?;
        self.mounts.get(self.mount).is_none_or(|m| m.hears[si]).then_some(si)
    }
}
