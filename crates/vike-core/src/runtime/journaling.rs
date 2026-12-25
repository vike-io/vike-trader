//! HOT: runs on every event a live run delivers (`push_ring_line`); the journal is cold; no split without an F0.
//! Write-ahead journal helpers, arm/refusal id minting, the cadence snapshot, and the recent-events ring writers.
//!
//! **A journal that cannot be opened ENDS THE PROCESS** (`runtime/journaling.rs`'s `refuse_start_journal_open`, called by `assemble_core`):
//! one stderr and log line with the io error's own words (a launch beside a live node is the interlock's `AddrInUse` sentence), exit code 1,
//! no panic and no backtrace. It is a library call that exits because `assemble_core` returns no `Result`; a test that provokes it must run
//! the core in a child process (`tests/journal/double_launch.rs`). The tradehub's root refuses a HELD journal earlier and by name
//! (`replay::restore_for_boot` takes the same lock), so this is the race on a fresh directory and the other failures (read-only or full disk).

use super::*;
use vike_model::TradingStatusCause;

// Repeated gate denials of one strategy order, counted in one journal record (format 35) instead of three each.
pub(super) mod denial_streaks;
mod records;
mod ring;
mod write_ahead;

/// **The most forecasts one mount's STEP may have journaled** (REVIEW-LIVE-MONEY M3); the rest of that step's are
/// refused ([`CoreThread::refuse_forecasts`]). A forecast is no order, so no order gate (`max_orders_per_window`,
/// the symbol check) bounds it, and every one is a journal frame written on the fold that serves every live
/// account: a sandboxed file's one reply (up to 64 MiB) could otherwise carry about a million. 512 holds a
/// cross-sectional strategy's one forecast per name over a few hundred names (about 75 KB of frames a step), and
/// counts toward the snapshot cadence as every record does, so the journal stays prunable.
pub(crate) const MAX_FORECASTS_PER_STEP: usize = 512;

/// **What the node held before the journal fence halted it** ([`CoreThread::halt_for_unwritable_journal`]): the EXIT
/// `Snapshot` states THAT, never the fence's halt ([`CoreThread::write_exit_snap`],
/// [`CoreThread::journaled_trading_state`]), so a clean stop restarts in what the accounts held before the outage (the
/// owner's 2A of 2026-11-24, decision 0279's addendum of that day). Every other `Snapshot` states the engines as they
/// ARE, halted: a refold from one denies what the live core denied, so a CRASH comes back halted and regenerates no
/// order the halt refused. Every word or rule that would set an engine's state while it holds is raised in here too
/// (an operator's node-wide or account-scoped word, a hold's release, the silence dead-man, a panic, an account that
/// joins, the drawdown latch), so the exit `Snapshot` states what the node would hold without the fence. No journal
/// format change: the `Snapshot`'s own `trading_state` carries it. A STALL's halt lifts by itself into the same states
/// (`journal_stall.rs`, decision 0279's amendment of 2026-11-25). Core-local, cold.
#[derive(Debug, Clone)]
pub(crate) struct JournalFenceHalt {
    /// The node's state (`CoreCold::node_floor`): what an account started during the halt would have taken.
    node: TradingState,
    /// Why the node is at least `node`, when a word or a rule raised it during the halt and the live core did not say
    /// so (a refused node-wide word, the drawdown latch): what a stall's lift reads it as.
    node_cause: Option<TradingStatusCause>,
    /// Each engine's, by engine index.
    engines: Vec<TradingState>,
    /// Set by [`CoreThread::write_exit_snap`] alone: the `Snapshot` being written is the last, so it states the priors.
    pub(crate) at_exit: bool,
    /// The stall's side (`journal_stall.rs`): whether and when this halt lifts by itself.
    pub(crate) stall: super::journal_stall::StallLift,
}

impl JournalFenceHalt {
    /// The state engine `index` held before the halt (an engine added since: the node's).
    pub(crate) fn prior(&self, index: usize) -> TradingState {
        self.engines.get(index).copied().unwrap_or(self.node)
    }

    /// The node's state before the halt: what an account that joins now takes as its own before its book is restored.
    pub(crate) fn node(&self) -> TradingState {
        self.node
    }

    /// A kept-up twin's hold on engine `index` was released to `free` (`CoreThread::hold_account`): a prior at the
    /// hold's floor (`hold`) goes back to `free`, never below the node's, as the live release does.
    pub(crate) fn release_hold(&mut self, index: usize, hold: TradingState, free: TradingState) {
        if let Some(prior) = self.engines.get_mut(index)
            && *prior == hold
            && free.strictness() < hold.strictness()
        {
            *prior = if self.node.strictness() > free.strictness() { self.node } else { free };
        }
    }

    /// What a word or a rule raised the node to during the halt says it is (`None`: nothing did, or the live core said
    /// it already).
    pub(crate) fn node_cause(&self) -> Option<TradingStatusCause> {
        self.node_cause
    }

    /// [`Self::raise`] by a word or a rule the live core cannot apply while the halt holds (a refused node-wide word,
    /// the drawdown latch): when the node rose, `cause` is what a stall's lift reads it as.
    pub(crate) fn raise_node(&mut self, st: TradingState, cause: TradingStatusCause) {
        if st.strictness() > self.node.strictness() {
            self.node_cause = Some(cause);
        }
        self.raise(st);
    }

    /// A node-wide word or a panic's halt: every engine and the node at least `st`.
    pub(crate) fn raise(&mut self, st: TradingState) {
        let raise = |s: &mut TradingState| {
            if st.strictness() > s.strictness() {
                *s = st;
            }
        };
        raise(&mut self.node);
        self.engines.iter_mut().for_each(raise);
    }

    /// An account-scoped word: engine `index` at least `st`. Whether that raised it (a looser word is clamped, as the
    /// live engine's is).
    pub(crate) fn raise_engine(&mut self, index: usize, st: TradingState) -> bool {
        if index >= self.engines.len() {
            self.engines.resize(index + 1, self.node);
        }
        let prior = &mut self.engines[index];
        let rose = st.strictness() > prior.strictness();
        if rose {
            *prior = st;
        }
        rose
    }
}

/// A catalog value the core's ring says by id ([`CoreThread::say_note`]): its id's word and its code (`error_code()`,
/// never `checked_error()`: the core renders no words; a test per variant proves each renders back).
pub(crate) trait RingNote {
    /// Its id's word: the ring line.
    fn word(&self) -> &'static str;
    /// Its code: the line's twin.
    fn code(&self) -> vike_errors::ErrorCode;
}

/// [`RingNote`] of each catalog the ring says through [`CoreThread::say_note`].
macro_rules! ring_note {
    ($($note:ty),+ $(,)?) => {$(
        impl RingNote for $note {
            fn word(&self) -> &'static str {
                self.id().word()
            }
            fn code(&self) -> vike_errors::ErrorCode {
                self.error_code()
            }
        }
    )+};
}
ring_note!(
    super::NoteCoreOrder,
    super::NoteCoreReconCancel,
    vike_model::RefusalOrderClientId,
    vike_model::RefusalOrderAccount,
);

/// How many denied orders the core keeps for `CoreSnapshot::denied_orders`
/// (`CoreThread::note_denied`): the alert mount reads them every summary tick, a few seconds apart.
pub(crate) const DENIED_ORDERS_KEPT: usize = 32;

/// How many notes about a linked group the core keeps for `CoreSnapshot::group_notes` (`CoreThread::note_group`):
/// `vike-trader`'s one-shot reads them within two seconds of its send.
pub(crate) const GROUP_NOTES_KEPT: usize = 32;

/// A runtime twin's `says` with its words read now (`vike_execution::RecentLine::Runtime`): the note stays in the ring
/// and every new observer's snapshot long after this process's text table may drop its texts (an event's error is kept
/// the same way by `vike_execution::RecentLine::of`). Off the fold's line: only a runtime note ([`CoreThread::say`])
/// reaches it.
#[cold]
#[inline(never)]
fn keep_note_error(error: &vike_errors::ErrorCode) -> Arc<vike_errors::KeptError> {
    Arc::new(vike_errors::KeptError::from(*error))
}

/// THE one twin writer ([`CoreThread::note_twin`], [`CoreThread::say`]): `line`'s twin numbered after the newest, in a
/// ring of the line ring's `cap`; copies only, and no allocation once the ring is full (the oldest goes before the
/// newest comes).
fn push_twin(
    ring: &mut std::collections::VecDeque<vike_execution::RecentNoteView>,
    cap: usize,
    line: vike_execution::RecentLine,
) {
    let sequence = ring.back().map_or(1, |n| n.sequence + 1);
    if ring.len() >= cap {
        ring.pop_front();
    }
    ring.push_back(vike_execution::RecentNoteView { sequence, line });
}

/// THE one runtime-note writer ([`CoreThread::say`], and `dispatch.rs`'s book lines, which write outside the core's
/// generic impl): `word` on the line `ring`, its twin saying `code` in `twins`, both of `cap`; nothing on a ring of
/// none (a history core).
pub(super) fn say_into(
    ring: &mut std::collections::VecDeque<std::sync::Arc<str>>,
    twins: &mut std::collections::VecDeque<vike_execution::RecentNoteView>,
    cap: usize,
    word: &'static str,
    code: vike_errors::ErrorCode,
) {
    if cap == 0 {
        return;
    }
    push_twin(twins, cap, vike_execution::RecentLine::Runtime { says: keep_note_error(&code) });
    push_ring_line(ring, cap, word.into());
}

/// **A recent-events line held in a list before the core that rings it can say it** (a boot note, a late join's, a
/// restore's, the journal restore's report: [`CoreThread::ring`]): a runtime note by its catalog id's word and code.
/// No line is held in words.
#[derive(Debug, Clone, PartialEq)]
pub enum PendingNote {
    /// A runtime note: its catalog id's word and its code ([`CoreThread::say`]).
    Said { word: &'static str, code: vike_errors::ErrorCode },
}

/// THE one ring writer: append `line` to the recent-events `ring`, then trim it to `cap` lines. The ring holds
/// RENDERED lines as `Arc<str>`, so publish clones a refcount per entry and never mutates the ring. Not generic, so
/// a writer outside the core's generic impl ([`say_into`]) writes through it too.
fn push_ring_line(
    ring: &mut std::collections::VecDeque<std::sync::Arc<str>>,
    cap: usize,
    line: std::sync::Arc<str>,
) {
    ring.push_back(line);
    while ring.len() > cap {
        ring.pop_front();
    }
}

/// **The write-ahead journal could not be opened: say why, in one line, and exit non-zero.** A
/// launch beside a live node (`io::ErrorKind::AddrInUse`, the single-writer interlock whose message
/// names the directory and the cure), a read-only or full disk: each used to surface as a panic and a
/// backtrace over the real sentence. A core that thinks it is journaling and is not is worse than one
/// that does not start (the reason this was never swallowed), so the start is refused.
///
/// ⚠ **It ends the PROCESS, from a library, on purpose**: `assemble_core` returns no `Result` (every
/// test and both spawn paths call it), and the caller is a root's start-up thread whose only
/// alternative is the panic this replaces. The line goes to the log and to stderr (where a unit's
/// output lands), because an exit does not flush a non-blocking log file. Start-up only, before the
/// first message; nothing on the fold. `tests/journal/double_launch.rs` holds the exit.
pub(super) fn refuse_start_journal_open(dir: &std::path::Path, e: &std::io::Error) -> ! {
    let line = format!(
        "vike-core: refusing to start: the write-ahead command journal at {} cannot be opened: {e}",
        dir.display()
    );
    tracing::error!(target: "vike_core::core", "{line}");
    eprintln!("{line}");
    std::process::exit(1)
}
