//! **A journal STALL's halt lifts by itself** (decision 0279's amendment of 2026-11-25).
//!
//! The journal fence halts the node when an order's record is not in the page cache within 1 s
//! (`journaling/write_ahead.rs`'s `halt_for_unwritable_journal`). On the production box on 2026-11-25 the btrfs filesystem under the project
//! folder held every write for 2-4 s four times, and each halt held every account until a person restarted the node.
//! A STALL is a write thread whose `pwrite` is held and then returns; a FAILURE one whose hand-offs fail or that is
//! gone (`vike_journal::JournalWriteHealth`). Only a stall lifts by itself:
//!
//! 1. **What the halt does is unchanged** while it holds: an order that opens risk is refused NOT SENT, a cancel, a
//!    confirm and a covered exit leave unrecorded. Their records are in the journal's stage all the same, and a held
//!    or failed hand-off is retried at the same position, so once the writer catches up the files hold every record,
//!    in order, those included: the journal is the one that left the process, with no gap.
//! 2. **It holds until the restart** when a hand-off FAILED (at the halt or since), the write thread is
//!    gone, the core could not frame a record (`CoreCold::journal_write_failed`), a handler panicked, another fault
//!    is set, or [`MAX_STALL_LIFTS_PER_HOUR`] lifts came in the hour before the halt (a writer that keeps stalling).
//!    The fault then says why (`FaultCore::JournalHeld` and its `JournalHold`) and the alert tells it again.
//! 3. **The lift.** At the drain boundary, at most every [`STALL_SAMPLE`], the core reads the write thread: a sample
//!    KEEPS UP when the thread has written everything the sample before it saw in the stage. After [`STALL_QUIET`] of
//!    samples that kept up the core writes a `Snapshot` of the halted engines (the re-anchor: a crash from here on
//!    refolds no record of the stall), and once that `Snapshot` is framed and in the page cache (`written` reached the
//!    stage's end read after it), the samples still keeping up, it LIFTS: every engine goes back to what the EXIT
//!    `Snapshot` would state (`journaled_trading_state`: the state before the halt, raised by every word or rule while
//!    it held, which is what a clean restart boots in), the node's state likewise, the fault clears, and a second
//!    `Snapshot` journals the lifted engines, so a refold from it trades as the live core does (an order after the lift
//!    waits on its fence for that `Snapshot` too). A fence that gives up again meanwhile starts the quiet over. A
//!    crash before the lift comes back halted; one after it comes back in the lifted state.
//! 4. **Said:** the halt in the fault's words (when, and that it lifts by itself), the lift at WARN and in the ring
//!    ("halted by a journal stall at T, lifted at T2 after the writer caught up"), and published as
//!    `CoreSnapshot::journal_fence_lifted`, which the tradehub's `journal_fence_halt` alert tells as it tells the halt.
//!
//! Cold: the boundary tests one bit (`RARE_JOURNAL_FENCE_HALT`) per drained batch while no fence halt holds; nothing
//! on the fold. Time is an INPUT, never an ambient read: the quiet, the samples and the hour are the core's injected
//! clock (`CoreConfig::clock`), which the boundary reads only while a fence halt holds and hands in as `now_ms`; the
//! times in the words are the core's `engine.now_ms`. A replay core holds no fence, so it never comes here.

use super::refusals::FaultCore;
use super::*;

/// **Why a fence halt holds until the restart** (the module doc's 2): the typed reason [`FaultCore::JournalHeld`] carries,
/// decided on by its variant, its words rendered where the fault is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalHold {
    /// The core runs with no journal.
    NoJournal,
    /// The journal's write thread is gone.
    WriterGone,
    /// A hand-off to the write thread failed (a full, read-only or failing disk).
    WriteFailed,
    /// The core could not frame a journal record (`CoreCold::journal_write_failed`).
    RecordUnframed,
    /// A handler panicked while the halt held.
    HandlerPanicked,
    /// Another fault holds the core.
    AnotherFault,
    /// The journal stalled again after [`MAX_STALL_LIFTS_PER_HOUR`] lifts within the hour.
    LiftsSpent,
}

impl std::fmt::Display for JournalHold {
    /// How often: once per rendering of a fault that holds a fence halt until the restart; never in a usual backtest
    /// (no journal).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            JournalHold::NoJournal => "the core has no journal",
            JournalHold::WriterGone => "the journal's write thread is gone",
            JournalHold::WriteFailed => {
                "a journal write FAILED (a full, read-only or failing disk)"
            }
            JournalHold::RecordUnframed => "the core could not frame a journal record",
            JournalHold::HandlerPanicked => "a handler panicked",
            JournalHold::AnotherFault => "another fault holds the core",
            JournalHold::LiftsSpent => "the journal stalled again after 3 lifts within the hour",
        })
    }
}

/// When a fence halt began, on the core's clock (`engine.now_ms`, epoch ms): shown as its UTC second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HaltedAt(pub(crate) i64);

impl std::fmt::Display for HaltedAt {
    /// How often: once per rendering of a fence halt's fault or of its lift; never in a usual backtest (no journal).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&vike_model::time::utc_rfc3339(self.0.div_euclid(1000)))
    }
}

/// How long the write thread must keep up before a stall's halt lifts: two of btrfs's default 30 s commits, so a
/// filesystem that stalls at every commit never lifts between two of them.
pub(crate) const STALL_QUIET: Duration = Duration::from_secs(60);

/// How often the boundary samples the write thread while a stall's halt holds: 100 times the write thread's tick, so a
/// writer that works is never caught one sample behind, and one held for longer is.
pub(crate) const STALL_SAMPLE: Duration = Duration::from_millis(100);

/// The most lifts in an hour: the halt that would be the next one within the hour holds until the restart.
pub(crate) const MAX_STALL_LIFTS_PER_HOUR: usize = 3;

const HOUR: Duration = Duration::from_secs(3600);

/// How long from `from_ms` to `to_ms` on the core's clock (zero when the clock went back).
/// How often: a few times per sample of a stall's lift, while a fence halt holds; never in a usual backtest (no
/// journal).
fn between(from_ms: i64, to_ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(to_ms.saturating_sub(from_ms)).unwrap_or(0))
}

/// **The stall's side of a fence halt** ([`crate::runtime::journaling::JournalFenceHalt`]): whether it lifts by itself, and
/// how far the lift has come. Core-local.
#[derive(Debug, Clone)]
pub(crate) struct StallLift {
    /// When the halt began (`engine.now_ms`), for the words.
    since_ms: i64,
    /// The write thread's failed hand-offs when the halt began: one more is a failure.
    failures: u64,
    /// Why the halt holds until the restart; `None` while it lifts by itself.
    held: Option<JournalHold>,
    /// The last sample: when (the core's clock), and where the stage ended then.
    sample: Option<(i64, u64)>,
    /// Since when every sample kept up (the core's clock).
    kept_up_since: Option<i64>,
    /// The re-anchor `Snapshot`: written (`Some(None)`), then framed, with the stage's end read after it.
    anchor: Option<Option<u64>>,
}

impl StallLift {
    /// The halt's fault: a stall's, or the outage's held until the restart. A lift clears that fault and no other.
    /// How often: once per fence halt and once per hold of one; never in a usual backtest (no journal).
    pub(crate) fn fault(&self) -> FaultCore {
        let since = HaltedAt(self.since_ms);
        match self.held {
            None => FaultCore::JournalStall { since },
            Some(why) => FaultCore::JournalHeld { since, why },
        }
    }

    /// A fence gave up again (`halt_for_unwritable_journal`): the quiet starts over, and the re-anchor with it.
    /// How often: once per fence that gives up again and per sample that did not keep up, while a fence halt holds;
    /// never in a usual backtest (no journal).
    pub(crate) fn fell_behind(&mut self) {
        self.kept_up_since = None;
        self.anchor = None;
    }
}

/// What a sample asks of the core once it is taken.
enum StallStep {
    Wait,
    Anchor,
    Lift,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **The stall's side of a fence halt that begins now** (`halt_for_unwritable_journal`): held until the restart
    /// when the module doc's 2 says so, else a stall that lifts by itself (the hour's lifts are counted at its first
    /// sample, on the clock the boundary hands in).
    /// How often: once per fence halt; never in a usual backtest (no journal).
    pub(crate) fn journal_stall_at_halt(&self) -> StallLift {
        let health = self.cold.journal.as_ref().map(vike_journal::Journal::write_health);
        let failures = health.map_or(0, |h| h.failures);
        let held = match &health {
            Some(h) => self.journal_halt_held(h, failures),
            None => Some(JournalHold::NoJournal),
        };
        let since_ms = self.hot.engine.now_ms;
        StallLift { since_ms, failures, held, sample: None, kept_up_since: None, anchor: None }
    }

    /// Why a fence halt must hold until the restart, read off the write thread `h` (`failures` is its count at the
    /// halt) and the core; `None`: a stall so far.
    /// How often: once per fence halt and once per sample of its lift; never in a usual backtest (no journal).
    fn journal_halt_held(
        &self,
        h: &vike_journal::JournalWriteHealth,
        failures: u64,
    ) -> Option<JournalHold> {
        if h.gone {
            Some(JournalHold::WriterGone)
        } else if h.failing || h.failures != failures {
            Some(JournalHold::WriteFailed)
        } else if self.cold.journal_write_failed {
            Some(JournalHold::RecordUnframed)
        } else if self.cold.safe_state_entered {
            Some(JournalHold::HandlerPanicked)
        } else {
            None
        }
    }

    /// **A fence halt holds until the restart from now on** (the module doc's 2): its words say why, as the core's
    /// fault when the fault is the halt's, said at ERROR and in the ring.
    /// How often: once per handler panic (the safe state) and per stall sample that finds a reason to hold; it acts
    /// once per fence halt and returns at its first test otherwise. Never in a usual backtest (no journal).
    #[cold]
    #[inline(never)]
    pub(crate) fn hold_journal_halt(&mut self, why: JournalHold) {
        let Some(fence) = self.cold.journal_fence_halt.get_mut() else { return };
        if fence.stall.held.is_some() {
            return;
        }
        fence.stall.held = Some(why);
        let held = fence.stall.fault();
        tracing::error!(target: "vike_core::core", "{held}");
        self.say_health(NoteCoreHealth::JournalHaltHeld { fault: held.clone() });
        // the fault is the halt's when its cause is the fence's: compared by variant, never by its words
        if let Some(fault) = self.cold.fault.get_mut().filter(|f| f.is_journal_fence()) {
            fault.cause = held;
        }
        self.hot.dirty = true;
    }

    /// **A stall's lift, one sample at a time** (the module doc's 3), on `now_ms`, the core's injected clock. The
    /// halt's first sample also counts the lifts of the hour before it ([`MAX_STALL_LIFTS_PER_HOUR`]).
    /// How often: once per drain boundary while a fence halt holds (`RARE_JOURNAL_FENCE_HALT`), its work at most every
    /// `STALL_SAMPLE`; never in a usual backtest (no journal).
    #[cold]
    #[inline(never)]
    pub(crate) fn tick_journal_stall(&mut self, now_ms: i64) {
        let Some(journal) = self.cold.journal.as_ref() else { return };
        let (health, framing) = (journal.write_health(), journal.snapshot_pending());
        let Some(stall) = self.cold.journal_fence_halt.as_ref().map(|f| &f.stall) else { return };
        if stall.held.is_some()
            || stall.sample.is_some_and(|(at, _)| between(at, now_ms) < STALL_SAMPLE)
        {
            return;
        }
        let first = stall.sample.is_none();
        let ours =
            self.cold.fault.as_ref().is_some_and(super::core_thread::Fault::is_journal_fence);
        let mut why = self
            .journal_halt_held(&health, stall.failures)
            .or_else(|| (!ours).then_some(JournalHold::AnotherFault));
        if first {
            self.cold.journal_stall_lifts.retain(|&at| between(at, now_ms) < HOUR);
            if why.is_none() && self.cold.journal_stall_lifts.len() >= MAX_STALL_LIFTS_PER_HOUR {
                why = Some(JournalHold::LiftsSpent);
            }
        }
        if let Some(why) = why {
            self.hold_journal_halt(why);
            return;
        }
        let Some(stall) = self.cold.journal_fence_halt.get_mut().map(|f| &mut f.stall) else {
            return;
        };
        let kept_up = stall.sample.is_none_or(|(_, end)| health.written >= end);
        stall.sample = Some((now_ms, health.staged_end));
        if !kept_up {
            stall.fell_behind();
            return;
        }
        let since = *stall.kept_up_since.get_or_insert(now_ms);
        let anchor = stall.anchor;
        let step = match anchor {
            None if between(since, now_ms) >= STALL_QUIET => {
                stall.anchor = Some(None);
                StallStep::Anchor
            }
            Some(None) if !framing => {
                stall.anchor = Some(Some(health.staged_end));
                StallStep::Wait
            }
            Some(Some(end)) if health.written >= end => StallStep::Lift,
            _ => StallStep::Wait,
        };
        match step {
            StallStep::Wait => {}
            // the halted engines as they are: a refold from here on reads no record of the stall
            StallStep::Anchor => self.write_snap(self.hot.engine.now_ms),
            StallStep::Lift => self.lift_journal_stall(now_ms),
        }
    }

    /// **The lift** (the module doc's 3): every engine and the node back to what the exit `Snapshot` would state, the
    /// fault cleared, said, and journaled by a `Snapshot` of the lifted engines. An engine the link dead-man holds
    /// stays `Halted` and goes back to its pre-halt state when its link does.
    /// How often: once per stall lifted, at most `MAX_STALL_LIFTS_PER_HOUR` an hour; never in a usual backtest (no
    /// journal).
    #[cold]
    #[inline(never)]
    fn lift_journal_stall(&mut self, now_ms: i64) {
        let Some(fence) = self.cold.journal_fence_halt.get_mut() else { return };
        // what the exit `Snapshot` would state is what a clean restart boots in, and what the lift restores
        fence.at_exit = true;
        let states: Vec<TradingState> =
            (0..=self.hot.extra_engines.len()).map(|i| self.journaled_trading_state(i)).collect();
        let Some(fence) = self.cold.journal_fence_halt.with(&mut self.rare, Option::take) else {
            return;
        };
        self.cold.node_floor = fence.node();
        if let Some(cause) = fence.node_cause() {
            self.hot.status.node_cause = cause;
        }
        for (index, st) in states.into_iter().enumerate() {
            if self.link_held(index) {
                if let Some(ldm) = self.cold.link_deadman.as_mut() {
                    ldm.release_prior_of(index, TradingState::Halted, fence.prior(index));
                }
            } else {
                self.engine_mut(index).trading_state = st;
            }
        }
        self.cold.fault.with(&mut self.rare, |f| *f = None);
        self.cold.journal_stall_lifts.push(now_ms);
        let at = self.hot.engine.now_ms;
        let (since, at_shown) = (HaltedAt(fence.stall.since_ms), HaltedAt(at));
        let lift = self.cold.journal_stall_lifts.len();
        let words = format!(
            "halted by a journal stall at {since}, lifted at {at_shown} after the writer caught up (lift {lift} of at \
             most {MAX_STALL_LIFTS_PER_HOUR} an hour): every account trades in the state it held before the halt",
        );
        tracing::warn!(target: "vike_core::core", "{words}");
        let max = MAX_STALL_LIFTS_PER_HOUR;
        self.say_health(NoteCoreHealth::JournalStallLifted { since, at: at_shown, lift, max });
        self.cold.journal_stall_lifted = Some(Arc::from(words));
        // the lift journaled: a refold from this `Snapshot` on trades as the live core does
        self.write_snap(at);
        self.hot.dirty = true;
        self.refresh_status();
    }
}
