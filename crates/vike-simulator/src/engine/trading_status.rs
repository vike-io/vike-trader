//! The run's trading-status clock (`StrategyEngine::advance_trading_status`): the ONE function both run
//! loops call where they move `now`, which passes the schedule's points and has the not-active policy
//! answer each change, a change into `LinkDeadman` first standing in for the link dead-man's trip (decision 0343).
//! The status, the predicate and the cancels are the broker's
//! (`crates/vike-simulator/src/engine/sim_broker/trading_status.rs`'s module doc).

use vike_model::{Strategy, TradingStatus, TradingStatusCause};
use vike_risk::{PolicyActions, not_active_policy_actions, trading_status_mount};

use super::{OrderBrokerSimulator, StrategyEngine};

impl<S: Strategy<OrderBrokerSimulator>> StrategyEngine<S> {
    /// Move the run's trading status to `now`: every point of `StrategyEngineConfig::trading_status` at
    /// or before it is passed, in order. The status the run starts at (the points the run's FIRST event
    /// passes) is no change; each later one is answered by the mount's policy through the ONE decision
    /// live asks (`vike_risk::not_active_policy_actions`): its opening orders cancelled
    /// (`OrderBrokerSimulator::cancel_opening_orders`), and under `Stop` the strategy's `on_stop`, after
    /// which no hook reaches it (`OrderBrokerSimulator::strategy_stopped`); else the strategy then HEARS the
    /// change (`Strategy::on_trading_status`, not warmup-gated; the start was told after `on_start`). In a
    /// portfolio run each mount's stop answers its own change, its budget latch folded in (`Self::mount_policy_stops`).
    /// A change INTO cause `LinkDeadman` is first the link dead-man's trip, which the run has no link for (decision
    /// 0343): every opening order of the run cancelled by the live core's own
    /// `vike_risk::PolicyActions::DEAD_MAN_LINK_TRIP` and every reduce-only one kept, before the policy, which adds no
    /// cancel for that cause.
    /// The bar loop calls it at each
    /// bar's open, so a point takes effect at the first bar that opens at or after it; the tick loop at
    /// each event. A point that repeats the state and cause standing keeps the `since_ms` it stood at, as
    /// live's refresh keeps it, so the read answers what the strategy was told. Nothing is passed, nothing
    /// allocated, with no schedule.
    pub(super) fn advance_trading_status(&mut self, now: i64) {
        while let Some(&new) = self.core.trading_status_due.front()
            && new.since_ms() <= now
        {
            self.core.trading_status_due.pop_front();
            let old = self.core.trading_status;
            if (new.state(), new.cause()) == (old.state(), old.cause()) {
                // no change: no policy, no tell, and the status stands since it began
                let since = old.since_ms();
                self.core.trading_status = match new.cause() {
                    None => TradingStatus::active(new.route(), since),
                    Some(c) => {
                        TradingStatus::new(new.route(), new.state(), c, since).unwrap_or(new)
                    }
                };
                continue;
            }
            self.core.trading_status = new;
            if !self.core.trading_status_started {
                continue;
            }
            // the run has no link: a change INTO the dead-man's cause stands in for its trip, which cancels what opens
            // and keeps what only reduces, by the core's own constant, before the policy (decision 0343)
            let link_deadman = Some(TradingStatusCause::LinkDeadman);
            if new.cause() == link_deadman && old.cause() != link_deadman {
                self.core.cancel_opening_orders(PolicyActions::DEAD_MAN_LINK_TRIP);
            }
            let actions = not_active_policy_actions(&old, &new, self.core.not_active_policy);
            // the cancel stays the run's: an unlatched mount's own change is the run's, and a latched mount holds no
            // opening order to cancel (its latch cancelled every order and refuses each new one)
            if actions.cancel_own_opening {
                self.core.cancel_opening_orders(actions);
            }
            let stop_run = self.mount_policy_stops(&old, &new, actions.stop_mount);
            // a status change is no decision: its hooks read the clock, not a bar's close (`OrderBrokerSimulator::deciding`)
            let deciding = std::mem::take(&mut self.core.deciding);
            // stopped FIRST: its `on_stop`'s orders meet the gate as a stopped strategy's (closing, never
            // opening), as live's drain judges a stopped mount's
            if stop_run && !self.core.strategy_stopped {
                self.core.strategy_stopped = true;
                self.strategy.on_stop(&mut self.core);
            }
            // the strategy HEARS the change, after the policy acted, as live tells it (decision 0305); one the policy
            // stopped hears nothing more
            if !self.core.strategy_stopped {
                self.strategy.on_trading_status(&mut self.core, &new);
            }
            self.core.deciding = deciding;
        }
        self.core.trading_status_started = true;
    }

    /// **The stops of the change `old` → `new`, mount by mount**, as live's `run_mount_policies` answers them: each
    /// mount its policy has not stopped answers ITS OWN change, the run's status before and after folded with its
    /// budget latch (`vike_risk::trading_status_mount`), through the one decision; an unlatched mount's is the run's
    /// own (`run_stops`). `true` when the run stops whole, as a plain run's strategy does (`on_stop`, nothing told
    /// after): the run's change stops and so does every latched mount's (always `run_stops` on a plain run). Else
    /// each mount whose own change stops it is marked `stop_due`, the latch's path, and `crate::mounted` stops it
    /// after the hook's fan-out.
    ///
    /// shortcut: a mount stopped through `stop_due` hears the tell's fan-out before its `on_stop`, where live stops
    /// it first; upgrade when the composite can stop one mount before a tell.
    fn mount_policy_stops(
        &mut self,
        old: &TradingStatus,
        new: &TradingStatus,
        run_stops: bool,
    ) -> bool {
        let policy = self.core.not_active_policy;
        let stops = |latched_at: Option<i64>| {
            let prior = trading_status_mount(*old, old.route(), latched_at);
            let next = trading_status_mount(*new, new.route(), latched_at);
            not_active_policy_actions(&prior, &next, policy).stop_mount
        };
        let mut running = self.core.mounts.iter().filter(|m| !m.stopped);
        if run_stops && running.all(|m| stops(m.latched_at)) {
            return true;
        }
        for m in self.core.mounts.iter_mut().filter(|m| !m.stopped) {
            m.stop_due |= stops(m.latched_at);
        }
        false
    }
}
