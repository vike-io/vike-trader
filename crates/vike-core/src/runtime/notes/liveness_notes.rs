//! **What the liveness watchdogs and the trading-state verbs say in the recent-events ring** ([`NoteCoreLiveness`]),
//! by catalog id and typed params, never in words: the core writes the id word as the line and the note as its typed
//! twin (`crate::runtime::journaling::ring`'s `say_liveness`), and a screen puts the words back (`vike_errors_table::words_of`).
//! Each template is the sentence `watchdog/liveness.rs` wrote itself before, byte for byte
//! (`crates/vike-core/src/runtime/tests/notes/mounts_liveness_notes.rs` keeps the old `format!`s and proves it per variant). A
//! clause a line said only sometimes is an id of its own, so a reader decides on the id, never on a word.
//!
//! A venue resume's verdict is typed both ways: [`NoteCoreVenueResumed`] what it did, [`RefusalCoreVenueResume`] why
//! it did not (`CoreThread::try_resume_venue`), each said inside its line and logged in its own words.

use vike_errors::List;
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{TradingState, Venue};

use crate::FaultCore;

/// A typed value a line writes as its `Debug` (a `TradingState` as `Halted`, a status cause as `Some(Operator)`, the
/// spelling the journal and the wire give it): its param is that text, so the sentence renders back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsDebug<T>(pub T);

impl<T: std::fmt::Debug> std::fmt::Display for AsDebug<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

vike_errors::error_enum! {
    /// **A line of the liveness watchdogs and the trading-state verbs** (`cold/liveness.rs`): the silence and link
    /// dead-men, a venue's resume, the node-wide and account-scoped states and a kept-up twin's hold. `state`, `asked`,
    /// `floor`, `from` and `to` are trading states, `account` an engine's route key.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreLiveness with ids NoteCoreLivenessId {
        /// The silence dead-man cancelled every order that can open, on every venue, keeping every reduce-only one
        /// (decision 0343); its action engages no halt.
        DeadmanTripped => "core.liveness.silence_deadman_tripped":
            "dead-man's switch TRIPPED: cancelled every order that can open; reduce-only orders stay",
        /// [`Self::DeadmanTripped`], and its action halted the node.
        DeadmanTrippedHalted => "core.liveness.silence_deadman_tripped_halted":
            "dead-man's switch TRIPPED: cancelled every order that can open; reduce-only orders stay + HALT engaged",
        /// The link dead-man tripped on `links` (each `venue/symbol [source]`) and cancelled their venues' orders that
        /// can open, keeping every reduce-only one (decision 0343); its action halts no venue.
        LinkDeadmanTripped { links: List } => "core.liveness.link_deadman_tripped":
            "link dead-man TRIPPED on {links}: cancelled that venue's orders that can open; its reduce-only orders stay",
        /// [`Self::LinkDeadmanTripped`], and the venue halted.
        LinkDeadmanTrippedHalted { links: List } => "core.liveness.link_deadman_tripped_halted":
            "link dead-man TRIPPED on {links}: cancelled that venue's orders that can open; its reduce-only orders stay \
             + that VENUE halted (re-arms when its link is Live again)",
        /// Every link of `venue` is up again: its engines went back to their state before the halt.
        LinkDeadmanRearmed { venue: Venue } => "core.liveness.link_deadman_rearmed":
            "link dead-man RE-ARMED {venue}: its links are Live again",
        /// The operator resumed `venue`.
        VenueResumed { venue: Venue, said: NoteCoreVenueResumed } => "core.liveness.venue_resumed":
            "operator RESUMED {venue}: {said}",
        /// The operator's resume of `venue` was refused, nothing changed.
        VenueResumeRefused { venue: Venue, why: RefusalCoreVenueResume } => "core.liveness.venue_resume_refused":
            "venue resume {venue} REFUSED: {why}",
        /// A node-wide `state` looser than `Halted` while the journal fence halts the node: refused for now, the word
        /// kept for the restart.
        NodeStateRefusedFence { state: AsDebug<TradingState>, fault: NoteCoreFault }
            => "core.liveness.node_state_refused_fence":
            "node-wide {state} REFUSED for now: the journal fence halted the node ({fault}), which trades again after \
             a restart, or by itself once a stall's writer has caught up; the word is kept: a clean restart or a \
             stall's lift comes back in what each account held before the halt, at least {state} (a crash comes back \
             halted)",
        /// A node-wide `state` looser than `Halted` on a faulted core: refused until the restart.
        NodeStateRefusedFault { state: AsDebug<TradingState>, fault: NoteCoreFault }
            => "core.liveness.node_state_refused_fault":
            "node-wide {state} REFUSED: the core faulted ({fault}) and never trades again until the tradehub restarts",
        /// A node-wide resume left `venue` halted: its link is still down.
        ResumeLeftHalted { venue: Venue } => "core.liveness.resume_left_halted":
            "RESUME LEFT {venue} HALTED: its link is still down (use trade venue resume {venue} --force)",
        /// A node-wide `state` reopened `count` accounts that held a stricter state of their own (`accounts`, each
        /// `route key (state)`).
        NodeReopened { state: AsDebug<TradingState>, count: usize, accounts: List }
            => "core.liveness.node_reopened":
            "node-wide {state} REOPENED {count} account(s) that had their own stricter state: {accounts}",
        /// An account-scoped `state` on an engine the link dead-man holds: kept for the venue's release.
        AccountStateSkippedRemembered { account: AccountRef, state: AsDebug<TradingState> }
            => "core.liveness.account_state_skipped_remembered":
            "SetAccountTradingState SKIPPED: account {account} stays Halted: the link dead-man holds its venue (use \
             trade venue resume); {state} is remembered for when the venue is released",
        /// [`Self::AccountStateSkippedRemembered`] of a state no stricter than what the engine returns to: dropped.
        AccountStateSkippedDropped { account: AccountRef, state: AsDebug<TradingState> }
            => "core.liveness.account_state_skipped_dropped":
            "SetAccountTradingState SKIPPED: account {account} stays Halted: the link dead-man holds its venue (use \
             trade venue resume); {state} is dropped",
        /// An account-scoped `state` landed as asked.
        AccountStateSet { account: AccountRef, state: AsDebug<TradingState> } => "core.liveness.account_state_set":
            "account {account} trading state -> {state}",
        /// An account-scoped `asked` landed at the node's stricter `floor`.
        AccountStateClamped { account: AccountRef, asked: AsDebug<TradingState>, floor: AsDebug<TradingState> }
            => "core.liveness.account_state_clamped":
            "SetAccountTradingState CLAMPED: account {account} asked {asked} but the node holds {floor} (a latch, a \
             node-wide halt or reduce, a fault, a kept-up twin's hold, or engines that all came up halted or reducing \
             after a restart): it is {floor}, and only a node-wide resume clears that",
        /// A kept-up twin's account held closing-only.
        AccountHeld { account: AccountRef } => "core.liveness.account_held":
            "account {account} HELD closing-only: a node-wide state cannot loosen it until the hold is released",
        /// A kept-up twin's hold released: its engine went `from` -> `to`.
        AccountHoldReleased { account: AccountRef, from: AsDebug<TradingState>, to: AsDebug<TradingState> }
            => "core.liveness.account_hold_released":
            "account {account} hold RELEASED: {from} -> {to}",
        /// An account-scoped command for a STOPPED account.
        AccountStateRefusedStopped { account: AccountRef } => "core.liveness.account_state_refused_stopped":
            "SetAccountTradingState REFUSED: {account}: the account is STOPPED (not running)",
        /// An account-scoped command for a route key no engine carries.
        AccountStateRefusedUnknown { account: AccountRef } => "core.liveness.account_state_refused_unknown":
            "SetAccountTradingState REFUSED: {account}: no engine for that route key",
    }
}

vike_errors::error_enum! {
    /// **What an operator's venue resume did** (`CoreThread::try_resume_venue`): `resumed` engines back to their state
    /// before the halt; with no recorded prior, every halted engine of the venue `lifted` (their route keys); forced
    /// with `down_count` links `down`.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreVenueResumed with ids NoteCoreVenueResumedId {
        /// The recorded priors, every link up.
        Restored { resumed: usize } => "core.liveness.venue_resumed.restored":
            "{resumed} engine(s) back to the state they held before the halt",
        /// No recorded prior: the node's state, every halted engine lifted.
        Unrecorded { resumed: usize, lifted: List } => "core.liveness.venue_resumed.unrecorded":
            "{resumed} engine(s) back to the state they held before the halt (no recorded prior: taken from the node's \
             state; lifted EVERY halted engine of the venue, an account halted on its own with `trade account halt` \
             included: {lifted})",
        /// The recorded priors, FORCED over links that are down.
        Forced { resumed: usize, down_count: usize, down: List } => "core.liveness.venue_resumed.forced":
            "{resumed} engine(s) back to the state they held before the halt; FORCED with {down_count} link(s) down \
             ({down}), their windows start over and a link that stays down trips again after the grace",
        /// No recorded prior, FORCED over links that are down.
        UnrecordedForced { resumed: usize, lifted: List, down_count: usize, down: List }
            => "core.liveness.venue_resumed.unrecorded_forced":
            "{resumed} engine(s) back to the state they held before the halt (no recorded prior: taken from the node's \
             state; lifted EVERY halted engine of the venue, an account halted on its own with `trade account halt` \
             included: {lifted}); FORCED with {down_count} link(s) down ({down}), their windows start over and a link \
             that stays down trips again after the grace",
    }
}

vike_errors::error_enum! {
    /// **Why an operator's venue resume changed nothing** (`CoreThread::try_resume_venue`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalCoreVenueResume with ids RefusalCoreVenueResumeId {
        /// The core has faulted: only a node-wide `resume` loosens the panic safe state.
        Faulted => "core.liveness.venue_resume.faulted":
            "the core has faulted (the panic safe state): only an operator `resume` loosens that",
        /// The link dead-man is not armed on this core.
        NotArmed { venue: Venue } => "core.liveness.venue_resume.not_armed":
            "the link dead-man is not armed on this core, so it holds no halt of {venue}'s to release (`resume` is the \
             node-wide verb)",
        /// The core runs no engine of `venue` and holds no halt of it.
        NoEngine { venue: Venue } => "core.liveness.venue_resume.no_engine": "this core runs no engine for {venue}",
        /// A link of `venue` is still down (`down` lists them) and the override was not given.
        LinkDown { venue: Venue, down: List } => "core.liveness.venue_resume.link_down":
            "{venue}'s link is still down ({down}) and the venue stays halted; send the override to resume it anyway, \
             or wait for the link",
        /// No recorded halt of `venue` and the node is `Halted`: that is a node-wide halt.
        NodeHalt { venue: Venue } => "core.liveness.venue_resume.node_halt":
            "the link dead-man holds no halt of {venue} and the node is Halted: that is a node-wide halt, and `resume` \
             lifts it",
        /// No engine of `venue` is `Halted`.
        NothingHalted { venue: Venue } => "core.liveness.venue_resume.nothing_halted":
            "no engine of {venue} is Halted: there is nothing to resume",
    }
}

vike_errors::error_enum! {
    /// **A core's fault as a line names it** (`core_thread.rs`'s `Fault`): its cause, and each flag of what failed
    /// after it, in the words the fault's `Display` adds.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreFault with ids NoteCoreFaultId {
        /// The cause alone.
        Cause { cause: FaultCore } => "core.liveness.fault.cause": "{cause}",
        /// The safe state's cancel-all sweep panicked too.
        SweepPanicked { cause: FaultCore } => "core.liveness.fault.sweep_panicked":
            "{cause} (cancel-all sweep also panicked)",
        /// The halt's `Snapshot` could not be journaled.
        SnapshotLost { cause: FaultCore } => "core.liveness.fault.snapshot_lost":
            "{cause} (its Snapshot could not be journaled)",
        /// Both.
        SweepPanickedSnapshotLost { cause: FaultCore } => "core.liveness.fault.sweep_panicked_snapshot_lost":
            "{cause} (cancel-all sweep also panicked) (its Snapshot could not be journaled)",
    }
}

impl NoteCoreFault {
    /// `fault` as a line names it: its cause, and its two flags as the variant.
    pub(crate) fn of(fault: &crate::runtime::core_thread::Fault) -> Self {
        let cause = fault.cause.clone();
        match (fault.sweep_panicked, fault.snapshot_lost) {
            (false, false) => NoteCoreFault::Cause { cause },
            (true, false) => NoteCoreFault::SweepPanicked { cause },
            (false, true) => NoteCoreFault::SnapshotLost { cause },
            (true, true) => NoteCoreFault::SweepPanickedSnapshotLost { cause },
        }
    }
}
