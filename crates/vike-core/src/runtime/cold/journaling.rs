//! COLD: the journaling role's free functions and the methods of its types, which no backtest path runs: what a
//! journal fence halt keeps (`JournalFenceHalt`'s methods), a catalog note's word and code (`RingNote`'s impls), the
//! ring's two writers (`push_twin`, `push_ring_line`: a history core's ring keeps no line), the one runtime-note
//! writer over them (`say_into`) with a runtime note's kept words (`keep_note_error`), and the refusal to start on a
//! journal that cannot be opened (`refuse_start_journal_open`). The role's contract and its types:
//! `crates/vike-core/src/runtime/journaling.rs`.

use crate::runtime::journaling::{JournalFenceHalt, RingNote};
use vike_model::TradingStatusCause;

use super::*;

impl JournalFenceHalt {
    /// The state engine `index` held before the halt (an engine added since: the node's).
    ///
    /// How often: once per engine at the exit `Snapshot` of a node a journal fence halted, and once per engine the
    /// link dead-man holds as a stall's halt lifts; never on a history core (it writes no journal).
    pub(crate) fn prior(&self, index: usize) -> TradingState {
        self.engines.get(index).copied().unwrap_or(self.node)
    }

    /// The node's state before the halt: what an account that joins now takes as its own before its book is restored.
    ///
    /// How often: once per account that joins while a journal fence halt holds, and once as a stall's halt lifts;
    /// never on a history core (it writes no journal).
    pub(crate) fn node(&self) -> TradingState {
        self.node
    }

    /// A kept-up twin's hold on engine `index` was released to `free` (`CoreThread::hold_account`): a prior at the
    /// hold's floor (`hold`) goes back to `free`, never below the node's, as the live release does.
    ///
    /// How often: once per kept-up twin's hold released while a journal fence halt holds; never on a history core (it
    /// writes no journal).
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
    ///
    /// How often: once as a stall's halt lifts; never on a history core (it writes no journal).
    pub(crate) fn node_cause(&self) -> Option<TradingStatusCause> {
        self.node_cause
    }

    /// [`Self::raise`] by a word or a rule the live core cannot apply while the halt holds (a refused node-wide word,
    /// the drawdown latch): when the node rose, `cause` is what a stall's lift reads it as.
    ///
    /// How often: once per node-wide word refused, and once per drawdown latch raised, while a journal fence halt
    /// holds; never on a history core (it writes no journal).
    pub(crate) fn raise_node(&mut self, st: TradingState, cause: TradingStatusCause) {
        if st.strictness() > self.node.strictness() {
            self.node_cause = Some(cause);
        }
        self.raise(st);
    }

    /// A node-wide word or a panic's halt: every engine and the node at least `st`.
    ///
    /// How often: once per node-wide halt or word (an operator's, a panic's, a watchdog's) while a journal fence halt
    /// holds; never on a history core (it writes no journal).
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
    ///
    /// How often: once per account-scoped word, per account that joins and per panicked teardown while a journal
    /// fence halt holds; never on a history core (it writes no journal).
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

/// [`RingNote`] of each catalog the ring says through [`CoreThread::say_note`].
macro_rules! ring_note {
    ($($note:ty),+ $(,)?) => {$(
        impl RingNote for $note {
            /// How often: once per catalog note said on a ring that keeps lines (`CoreThread::say_note`); never on a
            /// history core (its ring keeps no line).
            fn word(&self) -> &'static str {
                self.id().word()
            }
            /// How often: once per catalog note said on a ring that keeps lines (`CoreThread::say_note`); never on a
            /// history core (its ring keeps no line).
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

/// A runtime twin's `says` with its words read now (`vike_execution::RecentLine::Runtime`): the note stays in the ring
/// and every new observer's snapshot long after this process's text table may drop its texts (an event's error is kept
/// the same way by `vike_execution::RecentLine::of`). Off the fold's line: only a runtime note ([`CoreThread::say`])
/// reaches it.
///
/// How often: once per runtime note said on a ring that keeps lines (`say_into`); never on a history core (its ring
/// keeps no line).
#[cold]
#[inline(never)]
pub(in crate::runtime) fn keep_note_error(
    error: &vike_errors::ErrorCode,
) -> Arc<vike_errors::KeptError> {
    Arc::new(vike_errors::KeptError::from(*error))
}

/// THE one twin writer ([`CoreThread::note_twin`], [`CoreThread::say`]): `line`'s twin numbered after the newest, in a
/// ring of the line ring's `cap`; copies only, and no allocation once the ring is full (the oldest goes before the
/// newest comes).
///
/// How often: once per line a ring that keeps lines takes: a delivered event's (`CoreThread::note_twin`) or a runtime
/// note's (`say_into`); never on a history core (its ring keeps no line).
pub(in crate::runtime) fn push_twin(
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

/// THE one runtime-note writer ([`CoreThread::say`], and `cold/dispatch.rs`'s book lines, which write outside the core's
/// generic impl): `word` on the line `ring`, its twin saying `code` in `twins`, both of `cap`; nothing on a ring of
/// none (a history core).
///
/// How often: once per runtime note (`CoreThread::say`) and once per move of a symbol's paper book
/// (`cold/dispatch.rs`'s `say_book`); never per bar, order or fill of a usual run, and on a history core it returns at
/// its first test (its ring keeps no line).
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

/// THE one ring writer: append `line` to the recent-events `ring`, then trim it to `cap` lines. The ring holds
/// RENDERED lines as `Arc<str>`, so publish clones a refcount per entry and never mutates the ring. Not generic, so
/// a writer outside the core's generic impl ([`say_into`]) writes through it too.
///
/// How often: once per line a ring that keeps lines takes: a delivered event's (`CoreThread::push_line`) or a runtime
/// note's (`say_into`); never on a history core (its ring keeps no line).
pub(in crate::runtime) fn push_ring_line(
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
/// names the directory and the cure), a read-only or full disk. A core that thinks it is journaling
/// and is not is worse than one that does not start, so the start is refused.
///
/// ⚠ **It ends the PROCESS, from a library, on purpose**: `assemble_core` returns no `Result` (every
/// test and both spawn paths call it), and the caller is a root's start-up thread whose only
/// alternative is a panic and a backtrace over the real sentence. The line goes to the log and to
/// stderr (where a unit's output lands), because an exit does not flush a non-blocking log file.
/// `tests/journal/double_launch.rs` holds the exit.
///
/// How often: at most once per process, at assembly, when the journal cannot be opened.
pub(super) fn refuse_start_journal_open(dir: &std::path::Path, e: &std::io::Error) -> ! {
    let line = format!(
        "vike-core: refusing to start: the write-ahead command journal at {} cannot be opened: {e}",
        dir.display()
    );
    tracing::error!(target: "vike_core::core", "{line}");
    eprintln!("{line}");
    std::process::exit(1)
}
