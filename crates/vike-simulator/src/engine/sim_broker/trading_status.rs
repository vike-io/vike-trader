//! The account's TRADING STATUS in a run (decision 0305's backtest schedule): the status orders are judged
//! at, the live predicate asked before the rest of the gate, and the not-active policy's cancels.
//!
//! - **The status** is the [`StrategyEngineConfig::trading_status`] point the clock last passed
//!   (`StrategyEngine::advance_trading_status`, called where each run loop sets `now`), `Active` before the
//!   first. With no schedule it never leaves `Active`, and the predicate answers at its first arm: a run is
//!   byte-identical.
//! - **One predicate, as live**: `vike_risk::trading_status_admits`, asked FIRST in
//!   `OrderBrokerSimulator::gate_order` (before the mount leverage cap and the `risk_gate.is_none()`
//!   pass-through, so it refuses with no `[risk]` armed, as live's drain refuses before its gate), for a
//!   combo whole in `judge_combo`, and for a modify at its new terms in the seam's `modify`. A refusal lands
//!   in [`OrderBrokerSimulator::dropped`] in the live denial's words (`vike_model::RefusalOrderDenial`'s); a seam
//!   order's strategy hears `Denied` as for any gate refusal at its intake. A held order is judged at its
//!   release (`release_held` reaches `gate_order`), an OTO child when it arms.
//! - **`gate_order` reads no `reduce_only` flag**: every reduce-only verb clamps its size to the position
//!   before it (`OrderBrokerSimulator::reduce_only_size`), so its direction already reduces.
//!   shortcut: an exit resting while flat under `InBarRules::reduce_only_at_fill` is judged by its direction,
//!   so `Reducing` refuses it where live trusts its flag; upgrade when that rule meets a schedule in a run
//!   that matters.
//! - **A strategy the policy STOPPED** (`OrderBrokerSimulator::strategy_stopped`, set BEFORE its `on_stop`) may
//!   close, never open: `gate_order` and `judge_combo` refuse its opening order first, by the live drain's typed
//!   refusal (`vike_risk::RefusalExecutionRisk`'s `MountStopped`, put into words only for
//!   [`OrderBrokerSimulator::dropped`]), a covered reduce passing on to the status, as live's drain
//!   holds a stopped mount's opening orders before its gate. Its `on_stop`'s orders meet that rule like any.
//! - **The policy's cancels** ([`OrderBrokerSimulator::cancel_opening_orders`]) are the loss latch's path
//!   (`crates/vike-simulator/src/engine/sim_broker/mounts.rs`'s `latch_mount`) narrowed to the orders that
//!   open (`vike_risk::PolicyActions::cancels`): a reduce-only stop, exit or protective stop
//!   stays, and nothing is flattened. A change into `LinkDeadman` takes the same path first, with the live trip's
//!   own `PolicyActions::DEAD_MAN_LINK_TRIP` (decision 0343).

use vike_risk::{OrderShape, PolicyActions, RefusalExecutionRisk, trading_status_admits};

#[cfg(doc)]
use super::params::StrategyEngineConfig;
use super::state::OrderBrokerSimulator;

impl OrderBrokerSimulator {
    /// Why a strategy the not-active policy STOPPED is refused ONE order of `side` · `qty` on `symbols[si]`: one that
    /// is no covered reduce of the position there opens, and a stopped strategy opens nothing. `None` while running.
    pub(super) fn stopped_refusal(
        &self,
        si: usize,
        side: i32,
        qty: f64,
    ) -> Option<RefusalExecutionRisk> {
        if !self.strategy_stopped {
            return None;
        }
        let (position, qty) = self.cover_on_lot(si, side, qty);
        // a single order opens by its position (`vike_model::OrderIntentKind::opens_whatever_its_legs` answers no)
        let opens = const { vike_model::OrderIntentKind::Submit.opens_whatever_its_legs() }
            || !vike_model::is_covered_reduce(side, position, qty);
        opens.then_some(RefusalExecutionRisk::MountStopped)
    }

    /// Why the run's trading status refuses ONE order of `side` · `qty` on `symbols[si]` (its
    /// `reduce_only` flag as stated), or `None`: the live predicate over the account's position there, its
    /// denial the type the strategy hears (`Denied`, `ModifyDenied`; decision 0305).
    pub(super) fn trading_status_refusal(
        &self,
        si: usize,
        side: i32,
        qty: f64,
        reduce_only: bool,
    ) -> Option<vike_model::RefusalOrderDenial> {
        // `Active` admits every order whatever its position, so the lot is read under another status only
        let (position, qty) = if self.trading_status.state() == vike_model::TradingState::Active {
            (self.symbol[si].pos.size, qty)
        } else {
            self.cover_on_lot(si, side, qty)
        };
        let order = OrderShape::Order { side, qty, reduce_only };
        trading_status_admits(&self.trading_status, order, Some(position)).err()
    }

    /// The position on `symbols[si]` and an order's `qty` **as the gate reads a reduce**, the live engine's
    /// `cover_on_lot_of_key`: an order that opposes the position reads both on the lot the run holds the symbol to
    /// ([`Self::held_lot`], by `vike_model::reduce_on_lot`), so a close of the whole of a position a float dust off its
    /// lot is covered here as it is at the gate. Any other order, or a run holding no lot, reads both as they stand,
    /// with no lot looked up.
    ///
    /// How often: per order a stopped strategy sends, per order under a status that is not `Active`, and per order on a
    /// symbol whose quote rate is stale (its callers' rare arms).
    pub(super) fn cover_on_lot(&self, si: usize, side: i32, qty: f64) -> (f64, f64) {
        let position = self.symbol[si].pos.size;
        if !self.lot_held || !vike_model::is_reducing_direction(side, position) {
            return (position, qty);
        }
        vike_model::reduce_on_lot(side, position, qty, self.held_lot(si))
    }

    /// Why the run's trading status refuses a combo WHOLE (a combo has no position of its own: `Halted`
    /// refuses it, `Reducing` judges each leg in `gate_order`), or `None`.
    pub(super) fn trading_status_combo_refusal(&self) -> Option<RefusalExecutionRisk> {
        // a combo counts as opening whatever its legs do (`vike_model::OrderIntentKind::opens_whatever_its_legs`, the
        // one rule the door and the live drain read too: the owner's A9 of 2026-11-29), so a stopped strategy's is refused
        if self.strategy_stopped
            && const { vike_model::OrderIntentKind::Combo.opens_whatever_its_legs() }
        {
            return Some(RefusalExecutionRisk::MountStopped);
        }
        trading_status_admits(&self.trading_status, OrderShape::Combo, None)
            .err()
            .map(|denial| RefusalExecutionRisk::Plain { denial })
    }

    /// The not-active policy's cancels and the link dead-man's (`actions.cancels`): every working order of the run that
    /// opens. One
    /// placed through the seam ends heard under its id, `Canceled` as `Self::cancel_queue_id` ends it, an emulated
    /// parent with its child; an inherent verb's leaves the book, and so do a held one and every resting combo.
    /// Reduce-only orders and the protective stops stay. In a portfolio run every mount's go: the schedule and
    /// the policy are the run's.
    ///
    /// No seam order vanishes unheard (decision 0303): a seam order takes no release here (the seam's
    /// `place` refuses one), and a held OTO child of a cancelled list leg leaves the book with its parent
    /// (`cancel_group_leg`) and is told `Canceled` at the next delivery (`forget_ended_orders`), as the live
    /// core tells a dropped held leg (`tell_held_leg_dropped`).
    ///
    /// shortcut: at once, as the latch cancels (an order still in flight under the latency model lands
    /// after it), and an OTO child an inherent verb's parent parked stays parked; upgrade when a scheduled run
    /// with those meets a result that matters.
    pub(crate) fn cancel_opening_orders(&mut self, actions: PolicyActions) {
        for key in self.opening_emulated(actions) {
            self.cancel_emulated(key);
        }
        let opening = |b: &Self, si: usize, qid: u64| {
            b.symbol[si].pending.iter().any(|o| o.qid == qid && actions.cancels(o.reduce_only))
        };
        let filed: Vec<(usize, u64)> =
            self.order_ids.values().filter(|&&(si, qid)| opening(self, si, qid)).copied().collect();
        for (si, qid) in filed {
            self.cancel_queue_id(si, qid);
        }
        for st in &mut self.symbol {
            st.pending.retain(|o| !actions.cancels(o.reduce_only));
            st.held.retain(|h| !actions.cancels(h.order.reduce_only));
        }
        // a combo states no reduce-only: every resting one opens
        if actions.cancels(false) {
            for si in 0..self.symbols.len() {
                self.drop_combos_on(si);
            }
        }
    }
}
