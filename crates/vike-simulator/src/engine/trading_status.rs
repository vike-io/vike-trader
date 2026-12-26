//! The run's trading-status clock (`StrategyEngine::advance_trading_status`): the ONE function both run
//! loops call where they move `now`, which passes the schedule's points and has the not-active policy
//! answer each change. The status, the predicate and the cancels are the broker's
//! (`crates/vike-simulator/src/engine/sim_broker/trading_status.rs`'s module doc).

use vike_model::{Strategy, TradingStatus};
use vike_risk::not_active_policy_actions;

use super::{OrderBrokerSimulator, StrategyEngine};

impl<S: Strategy<OrderBrokerSimulator>> StrategyEngine<S> {
    /// Move the run's trading status to `now`: every point of `StrategyEngineConfig::trading_status` at
    /// or before it is passed, in order. The status the run starts at (the points the run's FIRST event
    /// passes) is no change; each later one is answered by the mount's policy through the ONE decision
    /// live asks (`vike_risk::not_active_policy_actions`): its opening orders cancelled
    /// (`OrderBrokerSimulator::cancel_opening_orders`), and under `Stop` the strategy's `on_stop`, after
    /// which no hook reaches it (`OrderBrokerSimulator::strategy_stopped`); else the strategy then HEARS the
    /// change (`Strategy::on_trading_status`, not warmup-gated; the start was told after `on_start`). The bar loop calls it at each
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
            let actions = not_active_policy_actions(&old, &new, self.core.not_active_policy);
            if actions.cancel_own_opening {
                self.core.cancel_opening_orders(actions);
            }
            // a status change is no decision: its hooks read the clock, not a bar's close (`OrderBrokerSimulator::deciding`)
            let deciding = std::mem::take(&mut self.core.deciding);
            // stopped FIRST: its `on_stop`'s orders meet the gate as a stopped strategy's (closing, never
            // opening), as live's drain judges a stopped mount's
            if actions.stop_mount && !self.core.strategy_stopped {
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
}
