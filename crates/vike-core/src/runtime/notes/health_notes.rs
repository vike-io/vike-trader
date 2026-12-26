//! **What the core says about its own health** (an account's trade link down or up, the journal fence's halt, its
//! hold until the restart, a stall's lift): [`NoteCoreHealth`], each line a runtime note (`CoreThread::say`), its ring
//! line the catalog id's word and its twin the id and typed params. Every template is the line's old words, byte for
//! byte, pinned per variant by `crates/vike-core/src/runtime/tests/notes/notes_render_back.rs`. The ring and its twins are
//! in no journal record, `Snapshot` or state hash (`crates/vike-journal/src/format.rs`).

use super::journal_stall::HaltedAt;
use super::refusals::FaultCore;
use super::*;

vike_errors::error_enum! {
    /// The core's notes about its health, each with its catalog id (the module doc).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreHealth with ids NoteCoreHealthId {
        /// The account's trade link is back: the stuck-order watchdog counts its orders afresh.
        TradeLinkUp { account: AccountRef } => "core.health.trade_link.up":
            "trade link up for {account}: stuck-order watchdog resumes",
        /// The account's trade link is down: the stuck-order watchdog defers its orders.
        TradeLinkDown { account: AccountRef } => "core.health.trade_link.down":
            "trade link down for {account}: stuck-order watchdog deferred",
        /// The journal fence halted the node, for `fault`.
        JournalHalt { fault: FaultCore } => "core.health.journal.halt": "HALT: {fault}",
        /// The fence's halt holds until the restart from now on, for `fault`.
        JournalHaltHeld { fault: FaultCore } => "core.health.journal.halt_held": "HALT HELD: {fault}",
        /// A stall's halt lifted by itself: lift `lift` of at most `max` an hour.
        JournalStallLifted { since: HaltedAt, at: HaltedAt, lift: usize, max: usize }
            => "core.health.journal.stall_lifted":
            "LIFT: halted by a journal stall at {since}, lifted at {at} after the writer caught up (lift {lift} of at \
             most {max} an hour): every account trades in the state it held before the halt",
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Say one [`NoteCoreHealth`] (`CoreThread::say`).
    #[cold]
    #[inline(never)]
    pub(crate) fn say_health(&mut self, note: NoteCoreHealth) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }
}
