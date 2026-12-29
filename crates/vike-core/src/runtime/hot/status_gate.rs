//! HOT: the status gate's answer on every strategy order (`status_denial`: one word test and three reads on a core
//! whose gate has nothing to refuse) and its kept all-clear on a core where some cause may refuse
//! (`status_denial_judged`: every order of a declared mount's backtest). The role's contract, the judgement and the
//! refusals: `crates/vike-core/src/runtime/cold/status_gate.rs`.

use super::*;
use crate::runtime::refusals::DrainRefusal;
use vike_marketdata::Symbol;
use vike_risk::OrderShape;

impl<C: ExecutionClient> CoreThread<C> {
    /// **Why the trading status refuses mount `mount_index`'s verb on its leg `name` (on `venue`)**, or `None`:
    /// its typed denial in its words ([`Self::account_refusal`]). `legs` are the verb's legs, each its shape and the
    /// symbol it trades as the strategy names it, judged WHOLE (`trading_status_admits_whole`); every name is its
    /// key (interned where its text entered), so a leg is found and read by handle. `whole` as for
    /// [`Self::order_status`]. Judged by EVERY cause active on the route, in this order, the first refusal standing:
    /// 1. a cause under which no order leaves ([`Self::engine_blocked`]), whatever the fold kept, so a down link
    ///    under an operator's `Halted` still refuses a covered exit;
    /// 2. the HALT file, by the `reduce_only` flag alone, as the execution client judges it (one law: no exit the
    ///    core passes that the client then refuses after the mint);
    /// 3. the restart window: while the route's account owes its first reconcile pass only a close leaves
    ///    (`crates/vike-core/src/runtime/cold/status_gate.rs`'s module doc);
    /// 4. the folded status, each leg against the position its engine's gate covers it by;
    /// 5. the mount's budget latch, STRICTER than its `Reducing`: every order is refused, a reduce too (a strategy
    ///    close beside the latch's own flatten could overshoot on a venue that puts no `reduce_only` on the wire);
    ///    under `flatten` only the latch's own flatten closes the mount's position, under `cancel_only` an operator
    ///    does (decision 0249's amendment of 2026-11-25).
    ///
    /// **A route judged clear is kept** (`CoreCold::status_clear`): a WHOLE verb on a route where nothing refused and
    /// the cache alone decided (no cause blocking the engine, no HALT file, the cached status `Active`, no latch) is
    /// answered `None` without the judgement while the slot's kept route is the verb's, until a status refresh or a
    /// plan move drops it; the HALT file and the latch, read live, still send the verb to the judgement. A debug build
    /// judges afresh at every such answer and asserts it is the same.
    ///
    /// **Nothing to refuse, nothing asked**: while the cache holds every status `Active` and no blocking cause
    /// ([`RARE_STATUS_NOT_ACTIVE`]), no account owes its first pass, none is stopped or a placeholder, no mount declared
    /// a leg ([`RARE_MOUNT_MULTI`]: a leg may name an account no engine runs), no NOT RUNNING row stands, no HALT file
    /// stands and the mount is not latched, no cause above can refuse, and the verb is answered `None` there (a debug
    /// build judges it all the same and asserts nothing refuses). `#[inline]`: such a core asks one word test and three
    /// reads here.
    ///
    /// How often: once per strategy verb the drain judges (`drain_submission`, `drain_buffered_general`): every order a
    /// strategy places.
    #[inline]
    pub(in crate::runtime) fn status_denial(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: Symbol,
        legs: &[(OrderShape, Symbol)],
        whole: bool,
    ) -> Option<DrainRefusal> {
        let gates = RARE_STATUS_NOT_ACTIVE
            | RARE_FIRST_PASS_OWED
            | RARE_RETIRED_ENGINES
            | RARE_PLACEHOLDERS
            | RARE_MOUNT_MULTI;
        if self.rare & gates == 0
            && !self.hot.status.halt_file
            && !self.hot.mount_latched[mount_index]
            && self.hot.config.not_running.is_empty()
        {
            debug_assert!(
                self.judge_status(mount_index, venue, name, legs, whole).0.is_none(),
                "mount {mount_index}'s verb refused on a core whose status gate has nothing to refuse"
            );
            return None;
        }
        self.status_denial_judged(mount_index, venue, name, legs, whole)
    }

    /// [`Self::status_denial`] on a core where some cause may refuse: the kept all-clear, else the judgement.
    ///
    /// How often: once per strategy verb on a core where some cause may refuse (a mount that declared a leg, a stopped,
    /// placeholder or not-running account, a status that is not `Active`, a first pass owed, the HALT file, a latched
    /// mount): on a declared mount's backtest every order, answered from the kept all-clear; never on a core whose
    /// status gate has nothing to refuse.
    #[inline(never)]
    fn status_denial_judged(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: Symbol,
        legs: &[(OrderShape, Symbol)],
        whole: bool,
    ) -> Option<DrainRefusal> {
        if whole
            && !self.hot.status.halt_file
            && !self.hot.mount_latched[mount_index]
            && self.cold.status_clear.get(mount_index).copied().flatten() == Some((venue, name))
        {
            debug_assert!(
                matches!(self.judge_status(mount_index, venue, name, legs, whole), (None, true)),
                "mount {mount_index}'s kept all-clear outlived a write of what the status gate reads"
            );
            return None;
        }
        let (refusal, clear) = self.judge_status(mount_index, venue, name, legs, whole);
        if clear {
            self.keep_status_clear(mount_index, venue, name);
        }
        refusal
    }
}
