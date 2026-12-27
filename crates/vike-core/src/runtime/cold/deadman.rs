//! The SILENCE dead-man's switch (auto cancel-on-silence): the AUTOMATIC counterpart to the manual HALT sentinel
//! (`vike_boot::halt`).
//!
//! ## What it does
//! When the live core observes that market data and venue events have been silent for longer than a configured
//! `timeout`, it TRIPS: on every engine it cancels every order that can OPEN and keeps every reduce-only one (a stop,
//! a take-profit, a bracket exit, a core-held stop: decision 0343, the link dead-man's law), through the ONE
//! order-write vocabulary (`cold/mount_policy.rs`'s `cancel_engine_opening`) and, for the
//! [`DeadManAction::CancelAllAndHalt`] action, ALSO engages HALT: both the in-process `trading_state = Halted` gate
//! (the `RiskGate` then denies every new order) AND, when `halt_file` is set, the SAME cross-process HALT sentinel
//! file the `ExecutionClientActor` submit boundary checks, so no new order can be placed until an operator clears it.
//!
//! ## OFF by default — zero overhead when disabled
//! [`crate::CoreConfig`]'s `deadman` is an `Option<DeadManSilenceConfig>`, `None` by default. When `None`: no
//! [`DeadManSilence`] state machine is built, no timer is armed, no waker is spawned for it, and the per-message
//! fold never touches it.
//!
//! ## Off the hot fold
//! The trip evaluation ([`DeadManSilence::check`]) runs at the drain-loop boundary on the `TimerWheel` cadence (a
//! sibling of the stuck-order watchdog's `StuckSweep`), NEVER the per-message fold, so the `p99 < 10µs` core-hop
//! gate is untouched. The only per-message cost is one monotonic-max store ([`DeadManSilence::observe`]) of the
//! freshest data/event timestamp, skipped (one test of `RARE_DEADMAN`) when the switch is disabled. One
//! `tracing::warn!` is emitted per trip (a second only when the HALT sentinel write fails).
//!
//! ## Freshness model
//! [`DeadManSilence`] is clock-free (its own doc says how). It mirrors the FRESHNESS HALF of
//! `vike_bridge_core::stream_health::StreamHealth` (observe newest data ts → trip once when it ages
//! past the threshold → recover/re-arm when fresh data resumes) as a self-contained latch: `StreamHealth` lives in
//! `vike-bridge-core`, which `vike-core` does not depend on, and the core has no signal for its transport-gap
//! gating. Like a fresh `StreamHealth` that `reset_freshness` never armed, a switch that has observed NO data yet
//! never trips: a core that never saw a live feed has nothing resting to cancel, and this avoids a nuisance trip
//! during pre-feed startup.

use std::path::PathBuf;
use std::time::Duration;

use vike_model::DeadManAction;

/// Opt-in dead-man's-switch configuration: [`crate::CoreConfig`]'s `deadman`, `None` (the default) = disabled (see
/// the module doc).
#[derive(Debug, Clone)]
pub struct DeadManSilenceConfig {
    /// How long market data / venue events may be silent before the switch trips. Compared strictly
    /// (`now - newest_data_ts > timeout` ⇒ trip), mirroring `StreamHealth`'s freshness boundary.
    pub timeout: Duration,
    /// What to do on trip (cancel-all, optionally + HALT).
    pub action: DeadManAction,
    /// The HALT sentinel file to write when the action engages HALT. Supplied by the BINARY via
    /// `vike_boot::halt::halt_path_from_env()`: env reads stay in binaries. `None` skips the file write (the
    /// in-process `trading_state = Halted` gate still engages); set it to the process's real HALT
    /// path so the automatic switch and the manual `touch HALT` write the SAME sentinel.
    pub halt_file: Option<PathBuf>,
}

/// The pure trip-logic state machine. Clock-free: the caller feeds `ts` (on each observed
/// data/event ingest) and `now_ms` (at each boundary check), so every transition is unit-tested
/// with an injected clock and zero wall-clock sleeps. Held in `CoreCold::deadman`, `Some` only when the switch is
/// on.
#[derive(Debug)]
pub(crate) struct DeadManSilence {
    /// The staleness threshold in ms (`timeout`), clamped `>= 1` so `now - newest > threshold` is a
    /// well-defined strict comparison even for a pathological zero timeout.
    threshold_ms: i64,
    action: DeadManAction,
    /// Newest observed data/event ts (monotonic-max). `None` = nothing observed yet ⇒ never trips (the module doc's
    /// freshness model).
    newest_timestamp: Option<i64>,
    /// `true` once the CURRENT outage tripped, so the trip fires exactly ONCE per outage, not every boundary tick
    /// while data stays silent. Cleared on recovery (fresh data again), which re-arms the switch for the next outage.
    tripped: bool,
}

impl DeadManSilence {
    /// How often: once per core assembled with the silence switch on (`CoreConfig::deadman`); never in a usual backtest
    /// (no switch).
    pub(crate) fn new(config: &DeadManSilenceConfig) -> Self {
        DeadManSilence {
            threshold_ms: (config.timeout.as_millis() as i64).max(1),
            action: config.action,
            newest_timestamp: None,
            tripped: false,
        }
    }

    /// The staleness threshold in ms. The sweep's timer ticks every half of it, clamped to 50 ms or more, as the
    /// stuck-order watchdog's does (`timers.rs`'s `arm_boundary_timers`).
    /// How often: once per arming of the timers of a core with the switch on; never in a usual backtest.
    pub(crate) fn threshold_ms(&self) -> i64 {
        self.threshold_ms
    }

    /// Record a data/event ingest at `ts`. Monotonic-max so an out-of-order older frame can't drag
    /// freshness backward (identical rule to `StreamHealth::observe_data`). Call on every liveness
    /// message (venue events + market data), NEVER on control/waker messages.
    /// How often: once per liveness message (a venue event, a market-data message) of a core with the switch on, behind
    /// `RARE_DEADMAN` (`cold/dispatch.rs`'s `observe_deadman`); never with the switch off, so never in a usual backtest.
    pub(crate) fn observe(&mut self, ts: i64) {
        self.newest_timestamp = Some(self.newest_timestamp.map_or(ts, |n| n.max(ts)));
    }

    /// Evaluate at `now_ms`. Returns `Some(action)` exactly ONCE when the newest observed data has
    /// aged strictly past the threshold and the switch has not already tripped this outage; `None`
    /// otherwise. Recovery (data fresh again) clears the trip latch, re-arming the switch for the
    /// next outage. Never trips before any data has been observed.
    /// How often: once per dead-man timer tick (half the threshold) of a core with the switch on; never in a usual
    /// backtest.
    pub(crate) fn check(&mut self, now_ms: i64) -> Option<DeadManAction> {
        let newest = self.newest_timestamp?;
        let stale = now_ms - newest > self.threshold_ms;
        if stale {
            if self.tripped {
                return None;
            }
            self.tripped = true;
            Some(self.action)
        } else {
            self.tripped = false;
            None
        }
    }

    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn is_tripped(&self) -> bool {
        self.tripped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(ms: u64, action: DeadManAction) -> DeadManSilenceConfig {
        DeadManSilenceConfig { timeout: Duration::from_millis(ms), action, halt_file: None }
    }

    #[test]
    fn action_engages_halt_predicate() {
        assert!(!DeadManAction::CancelAll.engages_halt());
        assert!(DeadManAction::CancelAllAndHalt.engages_halt());
    }

    #[test]
    fn advancing_data_never_trips() {
        let mut dm = DeadManSilence::new(&config(1000, DeadManAction::CancelAll));
        for t in [0i64, 500, 1000, 1500, 2000] {
            dm.observe(t);
            assert_eq!(dm.check(t), None, "fresh data at t={t} must not trip");
        }
        assert!(!dm.is_tripped());
    }

    #[test]
    fn no_data_observed_never_trips() {
        let mut dm = DeadManSilence::new(&config(1000, DeadManAction::CancelAll));
        assert_eq!(dm.check(10_000_000), None, "nothing observed ⇒ nothing to protect ⇒ no trip");
        assert!(!dm.is_tripped());
    }

    #[test]
    fn trips_after_timeout_of_no_data() {
        let mut dm = DeadManSilence::new(&config(1000, DeadManAction::CancelAll));
        dm.observe(0);
        assert_eq!(dm.check(1000), None, "lag == threshold is fresh (strict >)");
        assert_eq!(dm.check(1001), Some(DeadManAction::CancelAll), "one ms past threshold ⇒ trip");
        assert!(dm.is_tripped());
    }

    #[test]
    fn trips_exactly_once_per_outage() {
        let mut dm = DeadManSilence::new(&config(1000, DeadManAction::CancelAllAndHalt));
        dm.observe(0);
        assert_eq!(dm.check(2000), Some(DeadManAction::CancelAllAndHalt), "first stale tick trips");
        // later ticks in the SAME outage do not fire again
        assert_eq!(dm.check(3000), None);
        assert_eq!(dm.check(9999), None);
        assert!(dm.is_tripped());
    }

    #[test]
    fn recovery_re_arms_for_the_next_outage() {
        let mut dm = DeadManSilence::new(&config(1000, DeadManAction::CancelAll));
        dm.observe(0);
        assert_eq!(dm.check(2000), Some(DeadManAction::CancelAll), "first outage trips");
        assert!(dm.is_tripped());
        dm.observe(3000);
        assert_eq!(dm.check(3000), None, "fresh again ⇒ recovery, no trip");
        assert!(!dm.is_tripped(), "recovery re-armed the switch");
        assert_eq!(dm.check(4001), Some(DeadManAction::CancelAll), "second outage trips again");
        assert!(dm.is_tripped());
    }

    #[test]
    fn out_of_order_older_frame_does_not_re_arm() {
        let mut dm = DeadManSilence::new(&config(1000, DeadManAction::CancelAll));
        dm.observe(5000);
        // an out-of-order OLDER frame must not drag freshness backward
        dm.observe(1000);
        assert_eq!(dm.check(5500), None, "aged from newest (5000), lag 500 ⇒ fresh");
        assert_eq!(dm.check(6001), Some(DeadManAction::CancelAll), "aged from 5000, not 1000");
    }
}
