//! The history stepper's reads off the fold: its fault, engines, closed trades, failures and rejections, and the run's end.

use super::*;
use vike_execution::{CoreSnapshot, Engine};

impl<C: ExecutionClient> CoreStepper<C> {
    /// Why the core is in its safe state (a panic in the fold or a strategy), in the words a person reads; `None` while
    /// it is not.
    pub fn fault(&self) -> Option<String> {
        self.core.cold.fault.as_ref().map(ToString::to_string)
    }

    /// The engine at routing index `index` (0 = `new`'s `engine`, then `extras` in order).
    pub fn engine(&self, index: usize) -> &Engine<C> {
        self.core.engine(index)
    }

    /// Mount slot `mount`'s closed-trade ledger (0 = `CoreConfig::strategy`, then `CoreConfig::extra_mounts` in
    /// order): every round trip of the fills delivered to it, booked before the mount heard each fill
    /// (`CoreHot::mount_closed`, decision 0271 item 8), and its open lots. `None` before the mount's first fill.
    ///
    /// # Panics
    /// When no mount has slot `mount`.
    pub fn closed_ledger(&self, mount: usize) -> Option<&vike_trade_ledger::TradeClosedLedger> {
        CoreRead { core: &self.core }.closed_ledger(mount)
    }

    /// What mount slot `mount`'s strategy says its hooks failed with so far (`vike_model::Strategy::failures`, slots
    /// as [`Self::closed_ledger`]): read once at a backtest's end, into its record. `None` when no mount has the slot,
    /// or its strategy left it (a panic, decision 0302).
    pub fn failures(&self, mount: usize) -> Option<vike_model::StrategyFailures> {
        self.core
            .hot
            .mounts
            .get(mount)?
            .as_ref()
            .map(|m| vike_model::Strategy::failures(&*m.strategy))
    }

    /// The newest orders a venue REJECTED so far, in delivery order ([`CoreRejection`]), as many as the denials the core
    /// keeps: read once at a backtest's end, into its record's dropped orders. Only a history core keeps them (`new`
    /// arms the list; a live core's is off).
    pub fn rejections(&self) -> &[CoreRejection] {
        self.core.cold.history_rejections.as_ref().map_or(&[], |r| r.kept.as_slice())
    }

    /// How many orders a venue REJECTED so far, those [`Self::rejections`] no longer holds included.
    pub fn rejections_total(&self) -> u64 {
        self.core.cold.history_rejections.as_ref().map_or(0, |r| r.total)
    }

    /// **End every mount as the simulator ends a run**: each mount that heard `on_start` and was not stopped hears
    /// `on_stop` at the history clock, over its own broker, its orders drained as any hook's, under [`Self::send`]'s
    /// panic guard, then [`Self::boundary`]; a failure it raises is in [`Self::failures`]. Called once, after the run's
    /// last step and before reading the run (a live core's teardown tells no strategy).
    ///
    /// Answers the orders no bar is left to fill that an engine still holds live, each beside the stop's time, as a
    /// backtest's record lists them: DROPPED, each one's size what is left of it, its weight unknown (NaN). First
    /// every market order placed before the stop (one placed on a bars-only book's last bar waits for a next open that
    /// never comes; a `fill = "close"` mount's met that bar's close),
    /// `vike_model::RefusalBacktestOrder::NoBarLeftToFill`; then every order live after the stop that was not before,
    /// `vike_model::RefusalBacktestOrder::PlacedAfterLastMoment` (a bracket an `on_stop` placed is its entry and each
    /// held child, a row each). A limit or stop resting from before the stop is an open order, not one of them. Cold:
    /// once a run, out of every run loop's line.
    /// shortcut: only an engine's registry is read, so an order the core holds itself (an emulated or held one, or a
    /// rebalance's request waiting for its boundary) that an `on_stop` placed is not listed; read those stores too
    /// when a strategy's `on_stop` places one.
    #[cold]
    #[inline(never)]
    pub fn stop_mounts(&mut self) -> Vec<(i64, vike_model::OrderDrop)> {
        let now = self.now.load(Ordering::Relaxed);
        let engines = 1 + self.core.hot.extra_engines.len();
        // what rests before the stop, each by its engine and key, sorted for the search below
        let mut resting = Vec::new();
        for e in 0..engines {
            let registry = &self.core.engine(e).registry;
            let keys = registry.live_positions().filter_map(|at| registry.key_at(at));
            resting.extend(keys.map(|key| (e, key)));
        }
        resting.sort_unstable();
        self.core.fold_guarded(|core| {
            core.stamp_clock_at(now);
            core.stop_mounts_at_end(now);
        });
        self.core.boundary_with(false);
        let after = vike_model::RefusalBacktestOrder::PlacedAfterLastMoment.error_code();
        let no_bar = vike_model::RefusalBacktestOrder::NoBarLeftToFill.error_code();
        let (mut dropped, mut placed_after) = (Vec::new(), Vec::new());
        for e in 0..engines {
            let registry = &self.core.engine(e).registry;
            for at in registry.live_positions() {
                let (Some(key), Some(order)) = (registry.key_at(at), registry.figures_at(at))
                else {
                    continue;
                };
                let rested = resting.binary_search(&(e, key)).is_ok();
                let (into, reason) = match order.request.order_type {
                    _ if !rested => (&mut placed_after, after),
                    vike_model::OrderType::Market => (&mut dropped, no_bar),
                    // its remainder rests as a limit once a first fill priced it
                    vike_model::OrderType::MarketToLimit if order.filled_qty == 0.0 => {
                        (&mut dropped, no_bar)
                    }
                    _ => continue,
                };
                let listed = vike_model::OrderDrop {
                    symbol: order.request.symbol.to_string(),
                    reason: vike_errors::KeptError::from(reason),
                    size: order.request.qty - order.filled_qty,
                    weight: f64::NAN,
                };
                into.push((now, listed));
            }
        }
        dropped.append(&mut placed_after);
        dropped
    }

    /// End the run as the live core ends (the last fold, the client detach) and publish once: the snapshot.
    pub fn finish(mut self) -> Arc<CoreSnapshot> {
        self.core.teardown();
        self.core.cold.snapshot.load_full()
    }
}
