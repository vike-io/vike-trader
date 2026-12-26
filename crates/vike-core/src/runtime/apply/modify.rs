//! The ONE modify of a resting order, above the bridges: `OrderIntent::Modify` of a live order, whatever
//! the venue does underneath. Decision 0244 is the record; `vike_venues::venue_modify_mode` is the table
//! that says, per venue and per order kind, which of the three ways applies; `vike_execution::modify` is the
//! pure state machine this file carries out.
//!
//! * **Native** — the venue modifies in place: the engine's `modify_order` as it always was (risk gate,
//!   grid snap, `ExecutionClient::modify`, the venue's own `OrderModified` or non-terminal
//!   `OrderModifyRejected`). Nothing here touches it.
//! * **Cancel-then-new** — the venue cannot (a conditional order a venue keeps on a separate service, a
//!   venue with no modify at all: `crates/vike-venues/src/venue_modify_mode.rs`). The node places a NEW order with the changed terms and
//!   cancels the old one: a REDUCE-ONLY stop is placed FIRST and the old one is cancelled once the new
//!   one is answered (the position is never without a stop); anything else is cancelled first and
//!   placed when the venue says it is gone (a limit order loses its place in the queue, and the
//!   words say so). The ordering is read off the REPLACEMENT: a fired stop-limit is replaced by the
//!   plain limit it released, which goes cancel-first. A cancel-first replacement is SIZED when it is placed,
//!   not when it is planned: what the modify asked for less every fill the old order took since, counted as
//!   `Engine::final_filled` (the larger of the fills folded so far and the final filled quantity the venue's cancel
//!   answer states, `OrderCanceled::filled_qty`), floored to the lot ([`CoreThread::left_to_place`]). What is nothing
//!   or floors to no whole lot ends the modify `ModifyEnd::NothingLeft`, placing nothing; any other size is judged by
//!   the submit path's gate, the venue's minimum size included. A venue whose cancel answer states no count (its
//!   bridge's page says so) is sized from the folded fills alone, so a fill it reports after its `Canceled` is placed again (the
//!   `shortcut:` there). The replacement is a fresh order in every
//!   respect the rest of the node cares about (a minted order client id, the standard submit tail, the mount's
//!   ownership) but one: it keeps the id its strategy holds for the order (decision 0313), which moves to it; its order
//!   client id is the old one's next generation `…R<n>` where the engine's shape
//!   carries one (decision 0270: `CoreCold::order_client_id_successor` hands it to the mint), and
//!   `OrderRecord::replaces` keeps the OPERATOR'S first order client id as the name of the logical order, so a
//!   cancel or modify that names it reaches the live member of the chain ([`CoreThread::modify_head`]).
//! * **Refused** — an engine/venue that cannot modify refuses in words, which is the engine's own
//!   refusal (`Engine::modify_order`); this file adds none.
//!
//! # Where it is driven
//!
//! A modify is a COMMAND: [`CoreThread::modify_resting`] runs when it is applied. The second half of a
//! cancel-then-new waits for the venue, so it is driven at the drain-loop BOUNDARY ([`CoreThread::drive_modifies`],
//! once per drained batch and only while a cancel-then-new is in flight), reading the registry's status of the two
//! orders. No venue message is looked at and nothing is added to the fold: the `run` loop's one added
//! read is `self.modifies.is_empty()` beside the timer wheel's, per pass and not per message.
//!
//! ⚠ **A REPLAY core never places a replacement at its own boundary** (`CoreConfig::replay_core`): its
//! batches are not the live core's, so its `drive_modifies` reads no clock (a `JournalReplayQueueClock` read takes the
//! next record's stamp) and leaves a cancel-first modify waiting. The journal drives it:
//! [`CoreThread::place_journaled_replacement`] places the replacement at its `MintedSubmit` (the one naming
//! the order it `replaces`), at that record's stamp and size, where the live boundary placed it. A new-first one
//! was already placed inside the Modify the replay re-applied, so its record changes nothing there.
//!
//! # What is journaled
//!
//! The Modify command is journaled as it always was; the replacement rides the standard
//! submit path, so its order client id is minted and journaled by `journal_minted_submit`, whose `MintedSubmit` names
//! the order it `replaces` (read off `Engine::replacing`): the ONE record of a replacement, for an
//! operator's order and a mount's alike. A mount's is lowered by `lower_strategy_intent`, which writes no
//! write-ahead `StrategySubmit`: a replay re-applying one would place the order a second time. A restore
//! gives the replacement its predecessor's owner off that key. Its lifecycle is the venue's own journaled
//! events. The
//! lineage lives on the registry entry (`OrderRecord::replaces`, absent when `None`, so a snapshot and
//! its hash are unchanged for every order never replaced). The in-flight table below is core-local, like
//! the other cold tables beside it, but for ONE kind of modify: a CANCEL-FIRST one whose cancel is out and whose
//! replacement is not placed yet rides every `Snapshot` (`vike_journal::JournalSnapshotOrderModify`, [`CoreThread::modify_snap`]),
//! because the old order is going and nothing else holds the replacement: a restart that dropped it cancelled the order
//! and placed nothing (a stop could vanish). The boot puts it back ([`CoreThread::restore_modifies`]): a replay core
//! holds it as the live core did, for the tail's `MintedSubmit` to place; a LIVE boot first waits for the restore to
//! tell what became of the old order ([`OrderStageModify::Resumed`]), then places the replacement, or ends the
//! modify in words. Every other modify in flight at a restart is read back from the venue: new-first, both orders rest
//! (both reduce-only for a stop, so the position stays covered).
//!
//! # Its steps
//!
//! Where a modify stands in the core is ONE value, its [`OrderStageModify`] (waiting for its mount, waiting for proof
//! its old order ended, nothing placed, placed, re-keyed in the bracket's book, withdrawn), and ONE function with one
//! `match` answers what rests at the venue for it, what to send and what a take hears of it
//! ([`OrderStageModify::matched`]): the cancel's verbs, a flatten's take (`order_at_venue_modify`) and the `Snapshot`
//! (`modify_snap`) read that answer, never a field of their own. The proof a pass gives that a waiting modify's old
//! order is gone lives in that waiting stage (`Restored`'s and `Resumed`'s `gone`), so it dies with it.
//! The venue side's step is `vike_execution::modify::ModifyReplace`'s, untouched by the stage.
//!
//! **`apply/modify.rs` is the ONE modify of a resting order** (`docs/decisions/0244-one-amend-changes-a-resting-stop-or-limit-natively-where-the-venue-can-and-by-cancel-then-new-where-it-cannot.md`
//! is the record; `vike_venues::venue_modify_mode` the table; `vike_execution::modify` the pure state machine it carries out; the module
//! doc is the contract: native, cancel-then-new with a REDUCE-ONLY stop placed FIRST, refused). ⚠ Five traps. (1) **It is driven at the
//! drain-loop boundary** (`drive_modifies`, beside the timer wheel: one test of its bit of the core's `rare` word, `RARE_MODIFIES`, per pass while no cancel-then-new is open), off the
//! registry's status of the two orders, NEVER from the fold and never per message. (2) **The replacement goes through the standard submit
//! path** (`apply_intent_routed` for an operator's order, `lower_strategy_intent` for a mount's, under the strategy id the replacement
//! keeps): add NO new journal record for it, and do not place it any other way. ⚠ Its ONE record is its `MintedSubmit`, which names the
//! order it `replaces`; a mount's writes NO `StrategySubmit` (a re-applied one placed it twice: `tests/journal/modify_journal.rs`'s
//! `a_mounts_new_first_modify_replays_and_restores_one_replacement`). ⚠ **A REPLAY core never places a replacement at its own boundary**
//! (`CoreConfig::replay_core`): the refold re-applies that `MintedSubmit` as `Command::OrderOn` keyed by the OLD order client id
//! (`replay/refold.rs`'s `replay_tail`) and `place_journaled_replacement` places it at the record's stamp AND SIZE (never sized again:
//! live may have read a count no record carries, an adopted order's report, a row the restore translated). A journal from before the key
//! leaves a cancel-first replacement unplaced in a refold (its `MintedSubmit` names nothing it `replaces`; the refold itself is pinned by
//! `a_cancel_first_modify_refolds_as_live_across_replay_batch_boundaries`, same file). (3) **A bracket leg is re-keyed in `ContingencyBook` only once the replacement is ANSWERED** (`ModifyAct::CancelOld`), never when
//! it is placed: a refusal of a book member reads as "the protective exit died unfilled". A cancel-first modify of a bracket leg is refused
//! in words (`refuse_cancel_first_leg`). (4) `OrderRecord::replaces` names the chain's root on EVERY member (the first order too) so
//! a finished order that was never replaced is told apart from one that was without a scan (the live member is the newest live record naming the root,
//! `vike_execution::OrderChainMembers::live_member`), and it finds a member a journal `Snapshot` left out by its key's first
//! generation (`OrderIdKey::first_generation`), on the engine that holds a live member of its chain, else one whose rows name it, else its first generation's (`engine_of_chain_member`), so a refold acts
//! where the live core did. A member past its shape's cap or of a v1 chain is a fresh mint, whose key names no root: the
//! `Snapshot` carries a row of it (`vike_execution::execution_engine::OrderChainMembers`, journal format 49), which a refold and a boot both read.
//! ⚠ **A cancel finds the order it names through ONE function** (`CoreThread::order_location`, an `OrderLocation`): a store of
//! the core's own (a held exit, a held release, a core-held arm, a working emulated parent), else the live order, or why there is
//! none (not adopted yet, held as an `UnknownOrder` row, the chain ended, never placed here). The single cancel, the batch cancel
//! and both refusals match on it once; a modify asks its venue half's first step (`order_to_act_on`) after its own checks of the
//! same stores, which hold no key twice (`order_location_core`'s `debug_assert!`), so the two agree. An operator's command it
//! reaches nothing for is refused, typed, in that answer's words
//! (`refusals/unheld.rs`'s `unheld_cancel_reason`, `report_unheld_modify`), never dropped in silence (a cancel of an ended order of no chain says nothing, as it always did): give a new verb that names an
//! order no second copy of the walk (a modify writes the root the same book reads, `modify_root`, so moving an adopted
//! order extends its chain; a cancel, single or batch, withdraws a modify in flight by the order it reaches and by its chain's root, a mass cancel by its scope, and so one a `Snapshot` kept that still waits for its mount: `CoreCold::pending_modifies`, whose bind then ends it placing nothing). Only the LIVE
//! core forgets a chain's rows at a pass (`forget_unowed_chains`; a replay
//! core judges no restore). The in-flight table `CoreCold::modifies` is core-local, not state (a restart mid-modify leaves
//! both orders resting), EXCEPT a cancel-first modify whose cancel is out and whose replacement is not placed: it rides
//! every `Snapshot` (`modify_snap`, `vike_journal::JournalSnapshotOrderModify`) and the boot resumes it (`restore_modifies`): a live boot sends
//! the old order's cancel again and places the replacement only on PROOF the old order ended (`resume_told`: a pass's verdict, a
//! stated final count, or a count-less answer once a pass found it absent of a kind its client lists), else ends the modify
//! `ResumeUnconfirmed` in words, never a replacement beside an order that may rest; it is placed at what is LEFT (the row's
//! `filled_at_plan`, and the final count the cancel's answer or the pass's CANCELLED or EXPIRED row states, read off the rows AFTER the
//! restore translates them, `note_modify_final_counts`, so a wire-id or a venue-id venue's count is seen too; a pass's FILLED row ends it
//! `OldFilled` whatever count it states, since a bridge may state a count of 0 on such a row: its page says so), and a fill no count sizes ends it
//! unconfirmed, never in a whole fill's words; one whose mount or account is not up waits for it in every `Snapshot`
//! (`CoreCold::pending_modifies`, its count noted meanwhile) (`tests/journal/modify_restart.rs`). An operator's cancel of an old
//! order whose end is unproven (a waiting one's, a resumed one's still waiting) withdraws the modify and is still said NOT sent,
//! never "nothing of this order rests" (`withdraw_modifies`), and the modify ends `WithdrawnUnproven`, never `OldGone`. ⚠ A GIVE-UP (`CancelUnconfirmed`,
//! `ResumeUnconfirmed`) is the core's clock, which a refold would decide again on ITS clock, and a RESUMED modify's every end reads what
//! a replay core may not hold: `drive_modifies` journals a `Snapshot` without the modify at once, so no later record can bring it back,
//! and so does an unmount's drop of the ones its mount left waiting (`drop_pending_modifies_of`). (5) **A cancel-first replacement is sized when it is PLACED, not planned**
//! (`left_to_place`: the modify's size less every fill the old order took since the plan, floored to the lot). The fills are
//! `Engine::final_filled`, the ONE engine-side count (the contingency race's double fill reads it too): the larger of the registry's
//! folded `filled_qty` and the final count the venue's cancel answer states (`OrderCanceled::filled_qty`, where a bridge states
//! one, its cancel read-back included), so a fill the registry drops after `Canceled` is not placed again. The modify forgets a count an
//! earlier order under the same id left before it sends its cancel, and that cancel's count is never evicted while it waits
//! (`Engine::forget_filled_at_cancel`). A venue that states none is sized from the folded fills alone and a fill
//! it reports after its `Canceled` IS placed again (the `shortcut:` there). What is nothing or floors to no whole lot ends the modify
//! `ModifyEnd::NothingLeft` and places nothing (no zero size reaches the submit path), on a replay core too at its own boundary
//! (it never reads more filled than live did, and a resumed one's end is journaled anyway). Any other size goes to the submit
//! path's gate like every send: the venue's minimum size is the GATE's law (a pure reduce passes it), never re-spelt here. Suite:
//! `runtime/tests/apply/modify.rs`.

use super::*;
use crate::runtime::refusals::RefusalCoreOrder;
use vike_execution::modify::{
    ModifyAct, ModifyEnd, ModifyOrderStatus, ModifyPlacement, ModifyReplace,
};
use vike_model::events::CancelCause;
use vike_model::events::OrderModifyRejected;
use vike_venues::venue_modify_mode::{ModifyKind, ModifyMode, modify_note};

/// Who placed the order being modified, so its replacement is placed the same way.
#[derive(Debug, Clone)]
pub(crate) enum ModifyRoute {
    /// An operator's order, or any order no mount minted: placed again on the engine it rests on.
    Engine,
    /// A strategy mount's order: placed through the mount's own intent door, so the order client id is
    /// attributed to the mount and owned under the SAME id the strategy holds for the order it replaces (decision
    /// 0313: `id`, `None` for an order no placing verb made), its rebalance's beside it: the id moves to the
    /// replacement, and back to the old order if it stands.
    Mount {
        index: usize,
        id: Option<vike_model::OrderStrategyId>,
        rebalance: Option<vike_model::OrderStrategyId>,
    },
}

/// One cancel-then-new modify in flight. Core-local: never hashed; a cancel-first one waiting for its old order's end
/// rides every `Snapshot` ([`CoreThread::modify_snap`]), and only such one is back at boot. Its orders are held by KEY
/// (decision 0317): a command's key is compared, never a text. What the core knows of where it stands is ONE value,
/// its [`OrderStageModify`]; the venue side's step is the machine's (`fsm`).
#[derive(Debug)]
pub(crate) struct OrderModify {
    /// The key of the order the OPERATOR first named: the name of the logical order across every replacement.
    root: OrderIdKey,
    /// The live order being replaced.
    old: OrderIdKey,
    /// The engine both orders rest on.
    engine_index: usize,
    route: ModifyRoute,
    /// The replacement as it was PLANNED: no order client id yet, no contingency links. A cancel-first one is placed at
    /// this size less every fill the old order took since the plan ([`CoreThread::left_to_place`]).
    body: OrderRequest,
    /// What the old order had filled when `body` was planned.
    filled_at_plan: f64,
    fsm: ModifyReplace,
    /// Where it stands in the core's process ([`OrderStageModify`]).
    stage: OrderStageModify,
    /// Its ORIGIN: a modify a `Snapshot` kept, resumed by a LIVE boot ([`CoreThread::restore_modifies`]), whose every
    /// end is journaled at once ([`CoreThread::drive_modifies`]): a replay core may hold its old order otherwise or not
    /// at all (a pass's adoption is no record), so it never decides that end. `false`: begun here, or a replay core's.
    resumed: bool,
    /// The mount a `Snapshot` named for a modify this core holds on its engine, mounting none of it (a replay core of a
    /// session whose mounts' records it lowers on the engine): its own `Snapshot` names that mount again.
    kept_mount: Option<vike_model::MountId>,
}

/// **Where a cancel-then-new modify stands in the core's process**: the ONE stored step of a modify in flight
/// (`OrderModify::stage`) and of one a `Snapshot` kept that waits for its mount or account
/// (`CoreCold::pending_modifies`, only the two `Restored` steps). The venue side's step is
/// `vike_execution::modify::ModifyReplace`'s own (`Placing`/`Cancelling`); a refusal of the replacement by our risk gate
/// is no step (it ends the modify in the same drive, passed to [`CoreThread::finish_modify`] as a value), and an ended
/// modify is gone from its table. Every walk reads it through ONE `match`, [`Self::matched`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum OrderStageModify {
    /// A `Snapshot` brought it back after a restart, and it waits for its mount's bind or its account's join
    /// (`CoreCold::pending_modifies`): it sends nothing, nothing is placed, and its old order's end is unproven here.
    /// `gone`: a pass proved that order GONE meanwhile (`restore.rs`'s `restore_gone`), which its resume reads
    /// ([`Self::Resumed`]).
    Restored { gone: bool },
    /// The same, WITHDRAWN by a cancel ([`CoreThread::withdraw_modifies`]): it rides no `Snapshot`, and the bind or join
    /// that puts it in flight ends it in words, placing nothing.
    RestoredWithdrawn,
    /// Resumed by a LIVE boot, waiting for PROOF its old order ended ([`CoreThread::resume_told`]): nothing is placed
    /// meanwhile (the restore's verdicts on its old order are asked by that order's key, `OrderModify::old`). `owed`,
    /// the restore owed a verdict on it at the boot (an entry of its store not judged yet: leaving it with none is no
    /// proof); `since`, the first boundary that asked, the one that sent its cancel again; `gone`, a pass proved it
    /// ended (a terminal report, or quiet passes of a kind its client lists), the verdict that lets the replacement go
    /// out.
    Resumed { owed: bool, since: Option<i64>, gone: bool },
    /// In flight, nothing placed: cancel-first, its old order's cancel out; new-first, before its replacement is placed.
    Started,
    /// In flight, the replacement `new` placed.
    Placed { new: OrderIdKey },
    /// New-first, the replacement `new` ANSWERED and the contingency book's leg renamed to it (`ModifyAct::CancelOld`):
    /// the book keys the leg by `new_leg` (the old order's `old_leg` no longer), so a fill of the old order drives that
    /// leg at once (`apply/contingency.rs`'s `drive_contingency`).
    Rekeyed {
        new: OrderIdKey,
        old_leg: vike_execution::OrderCoreId,
        new_leg: vike_execution::OrderCoreId,
    },
    /// WITHDRAWN: someone cancelled the logical order. The next drive ends it, placing nothing more and cancelling the
    /// replacement `new` it placed; `unproven`, its old order's end was unproven when it was withdrawn (it waited for
    /// proof), so it ends `ModifyEnd::WithdrawnUnproven`, never `OldGone`; `rekeyed`, the legs a `Rekeyed` one had
    /// (`old_leg`, `new_leg`): its old order rests until its cancel is answered, and a fill of it before the drive
    /// still drives the replacement's leg at once ([`CoreThread::rekeyed_leg_of`]).
    Withdrawn {
        new: Option<OrderIdKey>,
        unproven: bool,
        rekeyed: Option<(vike_execution::OrderCoreId, vike_execution::OrderCoreId)>,
    },
}

impl OrderStageModify {
    /// **The ONE `match` on a modify's stage** (no `_` arm: a stage added later answers here or does not compile), for
    /// one in flight and one waiting alike: what every walk of the modifies reads ([`CoreThread::open_modifies`],
    /// [`CoreThread::order_at_venue_modify`], [`CoreThread::modify_snap`], the drive), with the modify's own data
    /// (`engine_index`, `root`, `old`, `body`) beside it. It answers the three questions: what of it RESTS at the venue
    /// (`new`, its replacement once placed), what is still to SEND (`waits`: while it waits, nothing is placed before
    /// proof its old order ended, and whether this process has sent that order's cancel again; `withdrawn`: the drive
    /// ends it, cancelling a replacement it placed), and what the strategy or operator HEARS (`unproven`: a withdrawal
    /// says no "nothing of this order rests" and ends `WithdrawnUnproven`).
    fn matched<'a>(
        &self,
        engine_index: usize,
        (root, old): (OrderIdKey, OrderIdKey),
        body: &'a OrderRequest,
    ) -> ModifyMatch<'a> {
        use OrderStageModify as S;
        let (new, waits, unproven, withdrawn) = match *self {
            S::Restored { .. } => (None, Some(false), true, false),
            S::RestoredWithdrawn => (None, Some(false), true, true),
            S::Resumed { since, .. } => (None, Some(since.is_some()), true, false),
            S::Started => (None, None, false, false),
            S::Placed { new } | S::Rekeyed { new, .. } => (Some(new), None, false, false),
            S::Withdrawn { new, unproven, .. } => (new, None, unproven, true),
        };
        ModifyMatch { engine_index, root, old, new, body, waits, unproven, withdrawn }
    }
}

/// How long a resumed modify whose old order the restore never owed waits for a proof before it ends
/// `ModifyEnd::ResumeUnconfirmed`: never shorter than the restore's own proof by silence
/// ([`vike_execution::recon::RESTORE_QUIET_PASSES`] over at least [`vike_execution::recon::RESTORE_MIN_QUIET_SPAN_MS`]).
/// One the restore owes waits for the restore's own verdict, whatever its time.
pub(crate) const RESUME_GIVE_UP_MS: i64 = vike_execution::recon::RESTORE_QUIET_PASSES as i64
    * vike_execution::recon::RESTORE_MIN_QUIET_SPAN_MS;

/// What [`CoreThread::resume_told`] answers.
enum ResumeTold {
    /// The machine reads the old order from here.
    Told,
    /// Nothing is told yet.
    Waits,
    /// The modify ends so.
    Ended(ModifyEnd),
}

impl OrderModify {
    /// What every walk reads of it ([`OrderStageModify::matched`]).
    fn matched(&self) -> ModifyMatch<'_> {
        self.stage.matched(self.engine_index, (self.root, self.old), &self.body)
    }

    /// Its replacement's key, once placed (a withdrawn one's too).
    fn replacement(&self) -> Option<OrderIdKey> {
        self.matched().new
    }

    /// Its stage, for a test to read.
    #[cfg(test)]
    pub(crate) fn stage(&self) -> OrderStageModify {
        self.stage
    }
}

/// What a walk reads of a modify ([`OrderStageModify::matched`]): one in flight, or one a `Snapshot` kept that waits for
/// its mount or account (`CoreCold::pending_modifies`, on the engine its route key names, nothing placed for it yet).
#[derive(Clone, Copy)]
struct ModifyMatch<'a> {
    engine_index: usize,
    root: OrderIdKey,
    old: OrderIdKey,
    /// Its replacement, once placed: what of it rests at the venue.
    new: Option<OrderIdKey>,
    body: &'a OrderRequest,
    /// `Some(resent)` while it waits for its mount or account or for proof its old order ended: nothing is placed
    /// before that proof, and `resent` says whether this process has sent that order's cancel again.
    waits: Option<bool>,
    /// Its old order's end is unproven here: a waiting one's (no pass adopted it yet), a resumed one's still waiting
    /// for proof ([`OrderStageModify::Resumed`]), a withdrawn one's that was. A cancel that reaches no live order
    /// does not show it gone, so such a withdrawal is said by no "nothing of this order rests"
    /// ([`CoreThread::withdraw_modifies`]).
    unproven: bool,
    /// A cancel withdrew it: no walk takes it again, no `Snapshot` keeps it, and the drive (or the bind) ends it.
    withdrawn: bool,
}

impl ModifyMatch<'_> {
    /// Whether a cancel naming any of `keys` (the id and the order it reaches), whose chain's root on engine
    /// `engine_index` is `root`, withdraws this modify ([`CoreThread::withdraw_modifies`]).
    fn withdrawn_by(&self, engine_index: usize, keys: [OrderIdKey; 2], root: OrderIdKey) -> bool {
        keys.into_iter().any(|k| k == self.root || k == self.old || self.new == Some(k))
            || (self.engine_index == engine_index && self.root == root)
    }
}

/// **Where the order a cancel names lies** ([`CoreThread::order_location`], by key): a store of the core's own, or a
/// venue place with the engine the verb acts on. Computed and returned, never stored: the single cancel, the batch cancel
/// and both refusals of an operator's (`crates/vike-core/src/runtime/refusals/unheld.rs`) match on it once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OrderLocation {
    /// A bracket exit or OTO child the core holds until its parent fills, by its number (`CoreCold::held_orders`,
    /// `RARE_HELD_ORDERS`): in no registry, at no venue.
    HeldOrder(OrderCoreId),
    /// An order held for its release, with no venue call, by its number (`CoreCold::held_releases`,
    /// `RARE_HELD_RELEASES`).
    HeldRelease(OrderCoreId),
    /// An operator's core-held stop, by its arm's key (`OrderEmulationBook::cond_engine`, `RARE_EMULATED_ARMS`): named
    /// by its arm id or by the explicit id it was armed under.
    EmulatedArm(OrderIdKey),
    /// A working emulated parent, by its number (decision 0275: `OrderEmulationBook::working`,
    /// `RARE_EMULATED_WORKING`): in a registry only at its end.
    EmulatedWorking(OrderCoreId),
    /// The live order to act on, on engine `engine`: the order named, or the live order of its modify chain.
    Live { engine: usize, order: OrderIdKey },
    /// No live order is held; the one named, or its chain's newest, is `head`, which the ownership file remembers from
    /// before a restart and the first reconcile pass has not adopted yet. On engine `engine`, as every place below.
    NotAdoptedYet { engine: usize, head: OrderIdKey },
    /// No live order is held; the one named, or its chain's newest, is `head`, which the venue reports and this node
    /// holds as the `UnknownOrder` row `row`.
    HeldAsRow { engine: usize, head: OrderIdKey, row: u64 },
    /// The order named has ended, and so has its modify chain (`chain`, when it is a member of one): `last` is the
    /// chain's newest order, the one named when it is none's.
    Ended { engine: usize, last: OrderIdKey, chain: bool },
    /// Nothing this node holds or remembers by that id: never placed here, or a mistyped id.
    Unknown { engine: usize },
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **Where the order a cancel names lies, found ONCE**: a store of the core's own ([`Self::order_location_core`],
    /// asked only while one of the four holds anything: ONE test of the rare word), else the live order to act on
    /// ([`OrderLocation::Live`]) or the one reason there is none ([`Self::order_not_live`], out of line). The cancel's
    /// single and batch arms act on it (`apply/routed.rs`), and an operator's cancel or modify it reaches nothing for is
    /// refused in its words (`crates/vike-core/src/runtime/refusals/unheld.rs`'s `report_unheld_cancel`), never dropped
    /// in silence. A modify keeps its own chain of the core's stores (the `Modify` arm: a rebalance's refusal sits between
    /// two of them) and asks only the venue half's first step ([`Self::order_to_act_on`]). A live order on a core of one
    /// engine that holds nothing is one test of the word and one registry read. Out of line: one call per cancel, kept
    /// out of `apply_intent_routed`, which every order crosses.
    #[inline(never)]
    pub(crate) fn order_location(&self, key: OrderIdKey) -> OrderLocation {
        if self.rare
            & (RARE_HELD_ORDERS | RARE_HELD_RELEASES | RARE_EMULATED_ARMS | RARE_EMULATED_WORKING)
            != 0
            && let Some(core) = self.order_location_core(key)
        {
            return core;
        }
        match self.live_order_named(key) {
            (engine, Some(order)) => OrderLocation::Live { engine, order },
            (engine, None) => self.order_not_live(engine, key),
        }
    }

    /// [`Self::order_location`]'s core half, out of line: the store of the core's own that holds `key`, each asked
    /// behind its own bit by the key and its number, `None` when none does. No two stores hold one key (the
    /// `debug_assert!`; `crates/vike-core/src/runtime/tests/apply/order_location.rs` drives each store in and out), so
    /// the order they are told in (held exit, held release, arm, emulated parent: the cancel's) is never behaviour.
    #[cold]
    #[inline(never)]
    fn order_location_core(&self, key: OrderIdKey) -> Option<OrderLocation> {
        let number = self.number_of_key(None, key);
        let held = number.filter(|&n| {
            self.rare & RARE_HELD_ORDERS != 0 && self.cold.held_orders.contains_key(n)
        });
        let release = number.filter(|&n| {
            self.rare & RARE_HELD_RELEASES != 0 && self.cold.held_releases.contains_key(n)
        });
        let arm =
            if self.rare & RARE_EMULATED_ARMS != 0 { self.core_held_arm_named(key) } else { None };
        let parent = number.filter(|&n| {
            self.rare & RARE_EMULATED_WORKING != 0 && self.cold.emulated.working.contains_key(n)
        });
        debug_assert!(
            [held.is_some(), release.is_some(), arm.is_some(), parent.is_some()]
                .iter()
                .filter(|&&b| b)
                .count()
                <= 1,
            "two core stores hold one key"
        );
        (held.map(OrderLocation::HeldOrder))
            .or(release.map(OrderLocation::HeldRelease))
            .or(arm.map(OrderLocation::EmulatedArm))
            .or(parent.map(OrderLocation::EmulatedWorking))
    }

    /// [`Self::order_location`]'s venue half, its first step, all a modify needs: the engine and the order a verb naming
    /// `key` acts on, the live one, else `key` itself (which the engine's verb answers as it always did: it sends nothing).
    #[inline]
    pub(crate) fn order_to_act_on(&self, key: OrderIdKey) -> (usize, OrderIdKey) {
        let (engine, live) = self.live_order_named(key);
        (engine, live.unwrap_or(key))
    }

    /// The engine of the order keyed `key` and the live order it names: itself, or its chain's live member
    /// ([`Self::modify_head`]).
    #[inline]
    fn live_order_named(&self, key: OrderIdKey) -> (usize, Option<OrderIdKey>) {
        let live =
            |e: &vike_execution::Engine<C>| e.registry.status_of(&key).is_some_and(|s| s.is_live());
        // a core of one engine: no engine to find, the live order or its chain's
        if self.hot.extra_engines.is_empty() {
            return (0, if live(&self.hot.engine) { Some(key) } else { self.modify_head(0, key) });
        }
        let engine = self.engine_of_chain_member(key);
        if live(self.engine(engine)) {
            return (engine, Some(key));
        }
        (engine, self.modify_head(engine, key))
    }

    /// [`Self::order_location`] of an order that is not live itself and leads to no live order, on engine `engine_index`,
    /// most specific first: an ended order of no chain; the order named itself, held as an `UnknownOrder` row or
    /// remembered from before a restart (what an order of no chain is told too); its chain's newest other member held
    /// as a row or remembered (the row where both name it, as for the order itself); the chain known and ended, named
    /// by its newest member; nothing. "Newest" is the highest key: a generation's, else the later mint's. The ownership
    /// file's entries are asked by the keys of the chain's members (every generation of the root and of each fresh mint
    /// a row names), each entry by the key its line was given where the file loaded: no text rendered or parsed. Out of
    /// line: an operator's command, or a strategy's of an ended order.
    #[cold]
    #[inline(never)]
    fn order_not_live(&self, engine_index: usize, key: OrderIdKey) -> OrderLocation {
        let engine = self.engine(engine_index);
        let (registry, chains) = (&engine.registry, engine.chains());
        // an ended order of no chain (a chain's root names itself): what it always was, nothing to name
        if registry.holds(&key) && !chains.is_member(registry, key) {
            return OrderLocation::Ended { engine: engine_index, last: key, chain: false };
        }
        if let Some((row, _)) = self.unknown_order_row(|k| k == key) {
            return OrderLocation::HeldAsRow { engine: engine_index, head: key, row };
        }
        let remembered =
            |k: OrderIdKey| self.rare & RARE_RESTORED_ORDERS != 0 && self.restored_holds_key(k);
        if remembered(key) {
            return OrderLocation::NotAdoptedYet { engine: engine_index, head: key };
        }
        let root = chains.root_of(registry, key);
        let of_chain = |k: OrderIdKey| chains.root_of(registry, k) == root;
        let kept = chains
            .keys_of(root, self.chain_keys_cap())
            .filter(|&k| k != key && remembered(k))
            .max();
        if let Some((row, head)) = self.unknown_order_row(of_chain)
            && kept.is_none_or(|k| k <= head)
        {
            return OrderLocation::HeldAsRow { engine: engine_index, head, row };
        }
        if let Some(head) = kept {
            return OrderLocation::NotAdoptedYet { engine: engine_index, head };
        }
        // a member held of the chain (never a live root no modify replaced, which an unminted `…R<n>` would name)
        let held = (registry.iter().map(|(k, _)| k))
            .filter(|&k| of_chain(k) && chains.is_member(registry, k));
        match held.chain(chains.members_of(root)).max() {
            Some(last) => OrderLocation::Ended { engine: engine_index, last, chain: true },
            None => OrderLocation::Unknown { engine: engine_index },
        }
    }

    /// The longest generation cap of the core's engines' id shapes, which a chain's keys are walked to
    /// (`vike_execution::OrderChainMembers::keys_of`): a key no registry holds is asked on engine 0, whose cap may be
    /// below the one of the engine that minted the chain.
    pub(crate) fn chain_keys_cap(&self) -> u8 {
        self.hot.order_client_id_plans.iter().map(|p| p.shape().max_gen).max().unwrap_or(0)
    }

    /// The newest held `UnknownOrder` row whose order's key `named` takes, and that key.
    fn unknown_order_row(&self, named: impl Fn(OrderIdKey) -> bool) -> Option<(u64, OrderIdKey)> {
        (self.cold.reconcile_alerts.iter())
            .filter(|(_, h)| h.kind == vike_model::ReconcileDivergenceKind::UnknownOrder)
            .filter_map(|(&row, h)| Some((row, h.reported_order.as_ref()?.order_client_id)))
            .filter(|&(_, k)| named(k))
            .max_by_key(|&(_, k)| k)
    }

    /// The live member of the chain `order_client_id` belongs to when it is NOT `order_client_id` itself, else `None`
    /// ([`Self::order_location`]'s walk).
    ///
    /// An operator names the order by the order client id they were given. After a cancel-then-new modify that
    /// order client id is a terminal order and its replacement carries a new one, linked by
    /// `OrderRecord::replaces`; a command naming ANY member of the chain therefore reaches the live
    /// one. Cold: the registry scan runs only when `order_client_id` itself is not live, which for an
    /// order that was never replaced is the "unknown or finished" answer it has always been.
    ///
    /// A member the registry does not hold, or holds with no lineage, is found across a restart
    /// (`vike_execution::OrderChainMembers`): a core rebuilt from a journal `Snapshot` holds an open chain's root but not
    /// a member that filled nothing (`vike_execution::Engine::journal_snapshot`), and a booted one holds only what its
    /// venue's first pass adopted, with no `replaces`. A generation's root is its key's first generation; a fresh mint's
    /// (a replacement past its shape's cap, a member of a v1 chain) is the row the `Snapshot` carried of it (journal
    /// format 49). So a command naming any member reaches the live one as the live core's does, and its engine is found
    /// the same way ([`Self::engine_of_chain_member`]). A flatten's take asks it too: a moved old order whose chain holds
    /// a live member is not lost (`watchdog/closes.rs`'s `put_back`).
    pub(crate) fn modify_head(&self, engine_index: usize, key: OrderIdKey) -> Option<OrderIdKey> {
        let engine = self.engine(engine_index);
        let chains = engine.chains();
        let root = match engine.registry.get(&key) {
            // live: it is the head
            Some(mo) if mo.status.is_live() => return None,
            Some(mo) => match mo.replaces {
                Some(root) => root,
                // finished and never part of a chain: there is nothing to follow
                None if chains.is_empty() && key.first_generation() == key => return None,
                None => chains.root_of(&engine.registry, key),
            },
            None => chains.root_of(&engine.registry, key),
        };
        chains.live_member(&engine.registry, root)
    }

    /// **The engine of the chain member keyed `key`**, which [`Self::modify_head`] is asked on:
    /// [`Self::engine_of_order_key`], else engine 0, but on a core of several engines a member NO registry holds (one a
    /// journal `Snapshot` left out, or a boot restored none of) is asked by its chain ([`Self::engine_of_chain_root`]).
    fn engine_of_chain_member(&self, key: OrderIdKey) -> usize {
        match self.engine_of_order_key(key) {
            Some(i) => i,
            None if self.hot.extra_engines.is_empty() => 0,
            None => self.engine_of_chain_root(key),
        }
    }

    /// [`Self::engine_of_chain_member`] on a core of several engines, when no registry holds `key` itself (or two do,
    /// which names engine 0 as before): the engine holding a live member of its chain (an adopted `…R<n>` of a root
    /// `key` too), else one whose rows name it (`vike_execution::OrderChainMembers`), else the engine of its first
    /// generation, else engine 0. Out of line: the core of one engine never reaches it.
    #[cold]
    #[inline(never)]
    fn engine_of_chain_root(&self, key: OrderIdKey) -> usize {
        let engines = 0..=self.hot.extra_engines.len();
        if self.engines_holding_key(key).next().is_some() {
            return 0;
        }
        let in_chain = |i: &usize| {
            let e = self.engine(*i);
            let chains = e.chains();
            chains.live_member(&e.registry, chains.root_of(&e.registry, key)).is_some()
        };
        if let Some(i) = engines.clone().find(in_chain) {
            return i;
        }
        let first = key.first_generation();
        // no generation and no row: no chain can name it
        if first == key && engines.clone().all(|i| self.engine(i).chains().is_empty()) {
            return 0;
        }
        let named = |i: &usize| {
            let e = self.engine(*i);
            e.chains().is_member(&e.registry, key) && !e.chains().is_empty()
        };
        engines
            .clone()
            .find(named)
            .or_else(|| (first != key).then(|| self.engine_of_order_key(first)).flatten())
            .unwrap_or(0)
    }

    /// Is a cancel-then-new modify of the order keyed `key` (its old or its new order) in flight?
    pub(crate) fn modify_in_flight(&self, key: OrderIdKey) -> bool {
        self.cold.modifies.iter().any(|a| a.old == key || a.replacement() == Some(key))
    }

    /// The first order of the chain the order keyed `key` belongs to (itself when it was never replaced), by the chain
    /// book's one reading (`vike_execution::OrderChainMembers::root_of`): an order a reconcile pass adopted after a
    /// restart carries no `replaces`, and its root is its first generation or its row, so moving it extends its chain.
    fn modify_root(&self, engine_index: usize, key: OrderIdKey) -> OrderIdKey {
        let engine = self.engine(engine_index);
        engine.chains().root_of(&engine.registry, key)
    }

    /// **A strategy's `Modify` the core acts on in no way** (decision 0127, amended 2026-11-19, the owner's "do
    /// all"): its order is none the core holds itself (a held bracket exit, an order held for its release, an
    /// emulated parent, a core-held arm), the venue's table takes it down the engine's native path (no
    /// cancel-then-new, no refusal), and the engine registry holds the head of its chain in no status a modify
    /// can reach (unknown, not yet accepted, ended). [`Self::modify_resting`] then hands it to
    /// `Engine::modify_order_with_trigger`, which returns before it sends, publishes, notes or marks anything, so
    /// the `Modify` changes no state a replay rebuilds (the engine's clock it sets is the next fold's, and outside
    /// `state_hash`). Such a modify is NOT journaled (`apply_strategy_intent_with_cancel_intent`): replaying it would
    /// change nothing, and on the CI box's maker it was ~96% of the strategy's intents and ~70% of the journal's bytes.
    /// Every other `Modify` is journaled as before. Pure; a few map reads at order cadence, never per message.
    ///
    /// Which inert case is which: a STRATEGY's modify of an order that is in no registry at all never reaches
    /// here, the drain answers it `ModifyDenied` first ([`Self::modify_names_no_order`]), so the `None` arm below
    /// is an operator's modify of an unknown id. An order not accepted yet (its modify is dropped, and a maker
    /// re-sends at the `Accepted`) and an ended one (its own terminal is what the mount hears) stay silent.
    pub(crate) fn modify_is_inert(&self, intent: &OrderIntent) -> bool {
        let OrderIntent::Modify { order_client_id: key, new_trigger_price, .. } = intent else {
            return false;
        };
        if self.core_holds_key(*key) {
            return false;
        }
        let (engine_index, head) = self.order_to_act_on(*key);
        let engine = self.engine(engine_index);
        match engine.registry.get(&head) {
            None => true,
            Some(mo) if mo.status.is_modifiable() => false,
            Some(mo) => {
                let mode = if new_trigger_price.is_some() {
                    engine.trigger_modify_mode_of(&mo.request)
                } else {
                    engine.modify_mode_of(&mo.request)
                };
                !matches!(mode, Some(ModifyMode::CancelThenNew | ModifyMode::Refused))
            }
        }
    }

    /// **Whether the core holds the order keyed `key` itself**, in a store no engine registry is: a bracket exit or
    /// OTO child held until its parent fills (`held_orders`) or a leg of the `contingency` book, an order held for its
    /// release, a working emulated parent, an arm (`cond_engine`), an operator's id a core-held stop was armed under
    /// (`OrderEmulationBook::spent_order_client_ids`: spent for the node's life, whether its stop rests or not), or a
    /// key of the row this core mints its arms in ([`Self::is_core_arm_key`]). The ONE answer for every verb that
    /// brings an id of its own (decision 0207's amendment of 2026-11-26): `refuse_explicit_order_client_id` and
    /// `order_key_in_use` ask it, and so does a modify. `restored_orders` is not a store here: it is the ownership
    /// file's, which a replay core never reads, so a refusal by it alone would refold as an accepted order.
    ///
    /// `#[inline]`, and only the stores' bits of `rare` and the key's row are read here; the lookups sit in the
    /// `#[cold]` [`Self::core_holds_keyed`]. On the measured submit hop (one explicit id, nothing held) the cost is one
    /// masked test, its predictable branch and one compare of the key's bits.
    #[inline]
    pub(crate) fn core_holds_key(&self, key: OrderIdKey) -> bool {
        (self.core_holds_any() && self.core_holds_keyed(key)) || self.is_core_arm_key(key)
    }

    /// Whether ANY store [`Self::core_holds_key`] asks holds something: one test of their bits of `rare` (the held
    /// orders and releases, the contingency book, the emulated book's arm side and working parents), nothing hashed.
    #[inline]
    fn core_holds_any(&self) -> bool {
        self.rare
            & (RARE_HELD_ORDERS
                | RARE_HELD_RELEASES
                | RARE_CONTINGENCY
                | RARE_EMULATED_ARMS
                | RARE_EMULATED_WORKING)
            != 0
    }

    /// [`Self::core_holds_key`]'s lookups, out of line: reached only on a node that holds something.
    #[cold]
    #[inline(never)]
    fn core_holds_keyed(&self, key: OrderIdKey) -> bool {
        self.keys_a_leg(key)
            || self.held_release_of_key(key).is_some()
            || self.emulated_parent_of_key(key).is_some()
            || self.arm_holds_key(key)
    }

    /// Whether an arm rests under `key` (its arm id) or the key is a spent operator's id: two binary searches of the
    /// arm stores, kept by key.
    fn arm_holds_key(&self, key: OrderIdKey) -> bool {
        self.cold.emulated.cond_engine.contains_key(key)
            || self.cold.emulated.spent_order_client_ids.contains_key(key)
    }

    /// **Whether `key` has the form of an arm id this core mints**, `{session}a{n}`
    /// (`crates/vike-core/src/runtime/cold/journal_records.rs`'s `mint_arm_id`), minted already or not: the core's own id space,
    /// never an explicit order's. Whether it sits in this core's arm row ([`Self::arm_row`]): a session row is its
    /// prefix and its form, so the row's number answers what the text's prefix did, with no text. A pure function of
    /// the key and the session, so a replay core answers what the live one did although it re-arms nothing the sweep
    /// re-armed (a re-arm's id is in no record a replay re-applies). (A text of the arm form with a non-canonical
    /// number, `…a007`, parses to a foreign key and is no arm key: no arm is minted so.)
    #[inline]
    pub(crate) fn is_core_arm_key(&self, key: OrderIdKey) -> bool {
        key.is_ours() && self.arm_row().is_some_and(|row| key.session() == row)
    }

    /// The session row of this core's arm ids, `{session}a` in canonical decimal (`mint_arm_id`'s form, which
    /// `vike_model::orders::client_id::OrderSessions::parse` splits there): asked of the core's one session table by
    /// the session's NUMBERS (`OrderSessions::arm_row`, no text) on the first ask, its number kept (the session is
    /// fixed at assembly). `None` on a core whose session is none or not of the generator's shape (a test's
    /// `sess1234`). A v2 session's arm key is built from it (`crates/vike-core/src/runtime/cold/journal_records.rs`'s
    /// `mint_arm_id`).
    #[cold]
    #[inline(never)]
    pub(crate) fn arm_row(&self) -> Option<u32> {
        let space = self.hot.order_client_id_gen.space()?;
        let sessions = self.hot.engine.registry.sessions();
        Some(*self.cold.arm_row.get_or_init(|| sessions.arm_row(space)))
    }

    /// The session row of this core's refusal ids, `{session}r` in canonical decimal: [`Self::arm_row`]'s twin
    /// (`OrderSessions::refusal_row`, by the session's numbers on the first ask, its number kept), `None` on the same
    /// cores. A v2 session's refusal key is built from it
    /// (`crates/vike-core/src/runtime/cold/journal_records.rs`'s `mint_refusal_id`).
    /// How often: once per intent the drain refuses (every hook of a strategy a trading status keeps refusing), so
    /// it is not `#[cold]` as the arm's is; one read of a set cell after the first.
    #[inline]
    pub(crate) fn refusal_row(&self) -> Option<u32> {
        let space = self.hot.order_client_id_gen.space()?;
        let sessions = self.hot.engine.registry.sessions();
        Some(*self.cold.refusal_row.get_or_init(|| sessions.refusal_row(space)))
    }

    /// **Whether a strategy's modify of the order keyed `key` names NO order**: the core holds none under it itself
    /// ([`Self::core_holds_key`]), no restore owes it (`restored_orders`, the ownership file's entries, asked by the
    /// key: a restored order the first reconcile pass has not judged yet still exists), and no engine registry holds
    /// the head of its chain. The drain answers such a modify `ModifyDenied` (`broker_drain.rs`'s
    /// `deny_modify_of_no_order`). Order cadence.
    pub(crate) fn modify_names_no_order(&self, key: OrderIdKey) -> bool {
        if self.core_holds_key(key)
            || (self.rare & RARE_RESTORED_ORDERS != 0 && self.restored_holds_key(key))
        {
            return false;
        }
        let (engine_index, head) = self.order_to_act_on(key);
        !self.engine(engine_index).registry.contains_key(&head)
    }

    /// The venue table's mode for a modify of `head`, which engine `engine_index`'s registry holds (`None` when it holds
    /// none): its trigger's when the modify `moves_trigger`, with whether it moves the trigger of a trigger kind. What
    /// [`Self::modify_resting`] acts on, and what says whether the apply answers a modify of an ended order
    /// (`refusals/unheld.rs`'s `report_unheld_modify`).
    pub(crate) fn modify_mode_at(
        &self,
        engine_index: usize,
        head: OrderIdKey,
        moves_trigger: bool,
    ) -> (Option<ModifyMode>, bool) {
        let engine = self.engine(engine_index);
        engine.registry.get(&head).map_or((None, false), |mo| {
            if moves_trigger {
                let kind = ModifyKind::of(&mo.request.order_type);
                (
                    engine.trigger_modify_mode_of(&mo.request),
                    kind.is_some_and(|k| k != ModifyKind::Limit),
                )
            } else {
                (engine.modify_mode_of(&mo.request), false)
            }
        })
    }

    /// **Whether the apply answers an operator's modify of `key`, an ENDED order a registry holds**, in its own words:
    /// before it reaches the order (two engines hold the id, `refuse_order_on_several_engines`; a rebalance's child,
    /// `refuse_rebalance_child_modify`), on a stopped account (`refuse_modify_on_stopped_account`), down the
    /// cancel-then-new path (`Engine::plan_replacement`'s `ReplaceNotResting`), or as a trigger move the venue table
    /// refuses. Its native path returns in silence (`Engine::modify_order_with_trigger`), which `refusals/unheld.rs`'s
    /// `report_unheld_modify` says instead. `false` for an order no registry holds. Cold: an operator's modify of an
    /// ended order.
    pub(crate) fn apply_answers_ended_modify(&self, key: OrderIdKey, moves_trigger: bool) -> bool {
        if self.engines_holding_key(key).nth(1).is_some()
            || (self.rare & RARE_WORKS_ORDERS != 0
                && !self.cold.rebalances.is_empty()
                && self.is_rebalance_child(key))
        {
            return true;
        }
        let engine_index = self.order_to_act_on(key).0;
        if !self.engine(engine_index).registry.holds(&key) {
            return false;
        }
        self.is_retired(engine_index)
            || matches!(
                self.modify_mode_at(engine_index, key, moves_trigger),
                (Some(ModifyMode::CancelThenNew), _) | (Some(ModifyMode::Refused), true)
            )
    }

    /// The `Modify` arm's LIVE-order half (a held bracket exit is edited in place by the caller before
    /// this is reached). Takes the mode from the venue table through the engine and acts on it:
    /// cancel-then-new starts a modify, every other answer is the engine's native path unchanged.
    /// `new_trigger_price` rides both: the replacement is placed at it, and a native modify sends it
    /// (`Engine::modify_order_with_trigger`, whose client refuses in words a trigger it
    /// cannot move).
    pub(super) fn modify_resting(
        &mut self,
        key: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now: i64,
    ) {
        let (engine_index, head) = self.order_to_act_on(key);
        // An operator's CORE-HELD stop is named by its arm id (or the explicit id it was armed under) and has no
        // order in the registry: the engine would take the modify for an unknown order client id and say nothing.
        // Say what to do instead.
        if self.rare & RARE_EMULATED_ARMS != 0 && self.core_held_arm_named(key).is_some() {
            let id = self.key_shown(key).to_string();
            self.refuse_modify(
                engine_index,
                key,
                RefusalCoreOrder::ModifyCoreHeldStop { id },
                now,
                None,
            );
            return;
        }
        // An order of a STOPPED account is not changed (decision 0169; decision 0305's verb table, `amend`: refused):
        // its client stays attached only for the stop's cancels, so a native modify would reach the venue on an
        // account nobody runs, and a cancel-then-new would cancel the order for a replacement the submit tail refuses.
        // Per modify, never per message: one `contains` on an empty list on every core that never stopped an account.
        if self.is_retired(engine_index) && self.engine(engine_index).registry.holds(&head) {
            self.refuse_modify_on_stopped_account(engine_index, head, now);
            return;
        }
        self.engine_mut(engine_index).now_ms = now;
        let (mode, moves_trigger_of_kind) =
            self.modify_mode_at(engine_index, head, new_trigger_price.is_some());
        // A trigger move the venue table refuses (decision 0244 item 8: an adapter that modifies the kind
        // in place but whose trigger move is unproven) is refused HERE: the engine's native path would
        // hand it to a client that may send it. A limit's trigger falls through to the engine's words.
        if moves_trigger_of_kind && mode == Some(ModifyMode::Refused) {
            let venue = self.engine(engine_index).venue;
            let refusal =
                vike_execution::execution_engine::RefusalExecutionOrder::TriggerModifyUnsupported {
                    venue,
                };
            self.refuse_modify_as(
                engine_index,
                head,
                (refusal.to_string(), refusal.checked_error()),
                now,
                None,
            );
            return;
        }
        if mode == Some(ModifyMode::CancelThenNew) {
            self.begin_replace(engine_index, head, new_qty, new_price, new_trigger_price, now);
            return;
        }
        let mut outbox = EventBusOutbox::default();
        // a strategy's gate denial is said through its mount's log (`denial_streaks.rs`)
        self.judged_modify(engine_index, head, now, |engine| {
            engine.modify_order_with_trigger(
                head,
                new_qty,
                new_price,
                new_trigger_price,
                now,
                &mut outbox,
            );
        });
        // A RiskGate veto publishes a NON-TERMINAL `OrderModifyRejected` (the order keeps its terms), so
        // this drives the same outbox path every other intent does — the rejection reaches the event
        // stream, the recent-events ring and, through the engine fold's capture of the registry order
        // (`vike_model::OrderEvent::from_event`), the mount that placed it: `ModifyDenied` for the gate's
        // typed refusal, `ModifyRejected` for every other (decision 0305).
        self.publish_and_drive_outbox(engine_index, outbox, now, &[]);
    }

    /// Say a modify cannot start: a non-terminal `OrderModifyRejected` on the order keyed `key`, its `error` the
    /// core's `refusal` (a screen renders it; its words are the log's and the ring line's), and a note. `denial` is
    /// our gate's typed refusal when it is one (a replacement the risk gate refused), so the strategy hears
    /// `ModifyDenied`; `None` is heard `ModifyRejected` (decision 0305, verdict 7).
    pub(crate) fn refuse_modify(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        refusal: RefusalCoreOrder,
        now: i64,
        denial: Option<vike_model::RefusalOrderDenial>,
    ) {
        let refused = (refusal.to_string(), refusal.checked_error());
        self.refuse_modify_as(engine_index, key, refused, now, denial);
    }

    /// [`Self::refuse_modify`], the refusal carried as its `error` (SPEC_NO_TEXT §5, a screen renders it), which every
    /// caller has: the ring says it by the `OrderModifyRejected` line's twin alone. `words` are the log's.
    pub(crate) fn refuse_modify_as(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        (words, error): (String, Option<vike_errors::ErrorCode>),
        now: i64,
        denial: Option<vike_model::RefusalOrderDenial>,
    ) {
        tracing::warn!(target: "vike_core::core", order_client_id = %self.key_shown(key), "{words}");
        debug_assert!(error.is_some(), "a refused modify's twin says it by its error: {words}");
        let mut outbox = EventBusOutbox::default();
        outbox.publish(Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: key,
            timestamp: now,
            denial,
            error: error.map(vike_errors::NestedError::new),
        }));
        self.publish_and_drive_outbox(engine_index, outbox, now, &[]);
    }

    /// Refuse the modify of `head`, an order of the STOPPED account engine `engine_index` holds ([`Self::modify_resting`]):
    /// its typed denial (`AccountStopped`, `AccountNotRunning` for a placeholder), so a mount hears `ModifyDenied`, in
    /// the stopped-account refusal's own words (`refuse_for_stopped_account`). Nothing reaches the client.
    #[cold]
    #[inline(never)]
    fn refuse_modify_on_stopped_account(
        &mut self,
        engine_index: usize,
        head: OrderIdKey,
        now: i64,
    ) {
        let (denial, said) = self.stopped_account_refusal(engine_index);
        let refusal = RefusalCoreOrder::ModifyAccountStopped { said: said.to_string() };
        self.refuse_modify(engine_index, head, refusal, now, Some(denial));
    }

    /// Refuse a cancel-first modify of a bracket's leg `head` (`old_request` is its request).
    fn refuse_cancel_first_leg(
        &mut self,
        engine_index: usize,
        head: OrderIdKey,
        old_request: &OrderRequest,
        now: i64,
    ) {
        let refusal = RefusalCoreOrder::ModifyBracketLeg {
            venue: old_request.venue,
            kind: old_request.order_type.as_str().to_string(),
        };
        self.refuse_modify(engine_index, head, refusal, now, None);
    }

    /// Start the cancel-then-new modify of the live order `head`.
    fn begin_replace(
        &mut self,
        engine_index: usize,
        head: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now: i64,
    ) {
        let root = self.modify_root(engine_index, head);
        if self.cold.modifies.iter().any(|a| a.root == root) {
            let order = self.name_of_key(root);
            self.refuse_modify(
                engine_index,
                head,
                RefusalCoreOrder::ModifyInFlight { order },
                now,
                None,
            );
            return;
        }
        if new_qty.is_none() && new_price.is_none() && new_trigger_price.is_none() {
            self.refuse_modify(engine_index, head, RefusalCoreOrder::ModifyNamesNothing, now, None);
            return;
        }
        let Some((old_request, filled_at_plan)) = self
            .engine(engine_index)
            .registry
            .get(&head)
            .map(|mo| (mo.request.clone(), mo.filled_qty))
        else {
            return;
        };
        // A cancel-first modify of a bracket's leg would break the group's link (the leg is cancelled,
        // and its replacement is not the leg the siblings name). A reduce-only stop goes new-first and
        // the book is re-keyed to the replacement, which keeps the link.
        // the head's number, asked only while the book holds a leg (a core with no group asks none)
        let head_leg = if self.rare & RARE_CONTINGENCY == 0 {
            None
        } else {
            self.number_of_key(Some(engine_index), head)
        };
        let is_leg = head_leg.is_some_and(|l| self.cold.contingency.contains(l));
        if ModifyPlacement::of(&old_request) == ModifyPlacement::CancelFirst && is_leg {
            self.refuse_cancel_first_leg(engine_index, head, &old_request, now);
            return;
        }
        let mut outbox = EventBusOutbox::default();
        let planned = self.judged_modify(engine_index, head, now, |engine| {
            engine.plan_replacement(head, new_qty, new_price, new_trigger_price, now, &mut outbox)
        });
        let Some(mut body) = planned else {
            self.publish_and_drive_outbox(engine_index, outbox, now, &[]);
            return;
        };
        body = strip_contingency_links(body);
        body.order_client_id = OrderIdKey::EMPTY;
        // The REPLACEMENT decides the ordering and the words, not the order it replaces:
        // `plan_replacement` replaces a FIRED stop-limit or limit-if-touched by the plain limit it
        // released, and placing that new-first would rest two reduce-only limits at once (an exit
        // doubled). Every other replacement keeps the old order's kind and flag, so this is the
        // ordering judged above; only a released kind can arrive here cancel-first on a bracket's leg.
        let placement = ModifyPlacement::of(&body);
        if placement == ModifyPlacement::CancelFirst
            && head_leg.is_some_and(|l| self.cold.contingency.contains(l))
        {
            self.refuse_cancel_first_leg(engine_index, head, &old_request, now);
            return;
        }
        let route = self.modify_route_of(head);
        let kind = ModifyKind::of(&body.order_type).unwrap_or(ModifyKind::Limit);
        if self.keeps_recent() {
            let mode = modify_note(ModifyMode::CancelThenNew, kind, body.reduce_only);
            let note = replacement_note(self.name_of_key(root), &body, mode);
            self.say_note(&note);
        }
        let mut a = OrderModify {
            root,
            old: head,
            engine_index,
            route,
            body,
            filled_at_plan,
            fsm: ModifyReplace::begin(placement, now),
            stage: OrderStageModify::Started,
            resumed: false,
            kept_mount: None,
        };
        match placement {
            ModifyPlacement::NewFirst => {
                if let Err(denied) = self.place_replacement(&mut a, now) {
                    let end = ModifyEnd::NewRefused { old_stands: true };
                    self.finish_modify(&a, end, denied, now);
                    return;
                }
            }
            ModifyPlacement::CancelFirst => {
                let engine = self.engine_mut(engine_index);
                // the count this cancel states sizes the replacement, never one an earlier order under the id left
                engine.forget_filled_at_cancel(a.old);
                engine.cancel_order_with_intent(
                    a.old,
                    OrderCancelIntent::Unspecified,
                    CancelCause::User,
                );
            }
        }
        self.cold.modifies.with(&mut self.rare, |modifies| modifies.push(a));
        self.pump_client();
    }

    /// How the order keyed `key` was placed: by a mount (with the id its strategy holds for it) or not.
    pub(crate) fn modify_route_of(&self, key: OrderIdKey) -> ModifyRoute {
        let facts = self.hot.orders.of_key(key);
        match facts.and_then(|f| f.mount) {
            Some(index) => ModifyRoute::Mount {
                index,
                id: facts.and_then(|f| f.strategy_id),
                rebalance: facts.and_then(|f| f.rebalance()),
            },
            None => ModifyRoute::Engine,
        }
    }

    /// Place the replacement through the standard submit path and record its lineage: the modify's stage is
    /// [`OrderStageModify::Placed`] from here. `Err(None)` when the submit refused before an order client id existed (no
    /// account, ambiguous route): the refusal is in the notes; `Err(Some(denial))` when our risk gate DENIED the minted
    /// replacement during this submit ([`Self::denied_since`]): it never rests, so the modify ends at once, never waiting
    /// out `PLACE_WAIT` as a silent venue, and the caller hands that typed refusal to [`Self::finish_modify`] (no stage
    /// keeps it). The strategy's id names the denied replacement until its `Denied` is heard, so that refusal reaches
    /// the strategy under its id.
    fn place_replacement(
        &mut self,
        a: &mut OrderModify,
        now: i64,
    ) -> Result<OrderIdKey, Option<vike_model::RefusalOrderDenial>> {
        let mut body = a.body.clone();
        // stamped at its placement, so the events its venue dates by the stamp carry their own time; its `day` still
        // counts from its chain's birth, which the core's day sweep reads off the root (`sweep_gtd_expiry`)
        body.timestamp = now;
        // the denials logged from here on are this submit's (a stale one under a reused successor id is not)
        let mark =
            self.cold.denied_orders.as_deref().and_then(<[_]>::last).map_or(0, |d| d.sequence);
        // The replacement's id is the old one's NEXT GENERATION (`…R<n+1>`, decision 0270) through the mint
        // path: `lower_submit`'s mint takes this pending successor, so it is journaled as every minted id is.
        // Cleared below whatever the submit did (a refusal before the mint leaves it untaken).
        let successor = self.modify_successor(a.engine_index, a.old);
        self.cold.order_client_id_successor.with(&mut self.rare, |s| *s = successor);
        // The engine's spot rule must not count the order this one replaces as a second sell: placed new-first,
        // both are live until the old one's cancel is answered (`Engine::replacing`).
        self.engine_mut(a.engine_index).replacing = Some(a.old);
        // ...nor the other legs of the group the old one is a leg of at their sum
        // (`vike_execution::ContingencyBook::linked_exits`).
        let linked = if self.rare & RARE_CONTINGENCY == 0 {
            None
        } else {
            self.number_of_key(Some(a.engine_index), a.old)
                .and_then(|old| self.linked_exits_named(old))
        };
        self.engine_mut(a.engine_index).linked_exits = linked;
        // Sent later than its author asked, as a held order's release is: past the `gtd` lifetime it keeps from the old
        // order it EXPIRES instead of resting (`lower_submit`'s one expiry law), and the modify ends on that refusal.
        self.rare |= RARE_RELEASING;
        // the replacement's number, as its lowering numbered it (`None`: refused before an id existed)
        let placed = match &a.route {
            ModifyRoute::Engine => {
                let (_, numbers) = self.apply_intent_numbered(
                    OrderIntent::Submit(Box::new(body)),
                    now,
                    OrderCancelIntent::Unspecified,
                    EngineRoute::Engine(a.engine_index),
                );
                numbers.first().copied()
            }
            // No `StrategySubmit`: a replay places the replacement off the Modify it re-applies (new-first)
            // or off its `MintedSubmit` (cancel-first), and a re-applied record of its own would place it twice.
            // the replacement keeps the strategy's id (and its rebalance's): its ownership line carries it, and the id
            // moves to it from the old order (`own_order`), so an event or a fill of either is the strategy's one order
            ModifyRoute::Mount { index, id, rebalance } => {
                let owned = id.map(|id| (id, ""));
                let outer = self
                    .cold
                    .placing_rebalance
                    .with(&mut self.rare, |p| std::mem::replace(p, *rebalance));
                let placed = self.lower_strategy_intent(
                    OrderIntent::Submit(Box::new(body)),
                    now,
                    *index,
                    OrderCancelIntent::Unspecified,
                    owned.as_slice(),
                );
                self.cold.placing_rebalance.with(&mut self.rare, |p| *p = outer);
                // its number, one per id the lowering returned (`last_lowered`)
                if placed.is_empty() {
                    None
                } else {
                    self.hot.last_lowered.first().copied().flatten()
                }
            }
        };
        self.cold.order_client_id_successor.with(&mut self.rare, |s| *s = None);
        self.rare &= !RARE_RELEASING;
        self.engine_mut(a.engine_index).replacing = None;
        self.engine_mut(a.engine_index).linked_exits = None;
        let Some(placed) = placed else { return Err(None) };
        let new = self.key_of_leg(placed);
        // Every member of the chain names its root, the first order included (it names itself), so a
        // finished order that was NEVER replaced is told apart from one that was without a scan.
        for member in [a.old, new] {
            if let Some(mo) = self.engine_mut(a.engine_index).registry.get_mut(&member) {
                mo.replaces = Some(a.root);
            }
        }
        // The strategy's id now names the replacement (`own_order` moved it at the lowering; the old order's terminal
        // retires nothing it no longer holds). A failed modify puts it back (`finish_modify`).
        a.stage = OrderStageModify::Placed { new };
        match self.denied_since(mark, new) {
            Some(denial) => Err(Some(denial)),
            None => Ok(new),
        }
    }

    /// The typed refusal our risk gate gave the order keyed `key` after denial sequence `mark`, when it denied it:
    /// an entry of the denied orders the core keeps (`journaling/ring.rs`'s `note_denied`), which a submit's denial joins
    /// before the submit returns. Order cadence, never the fold.
    fn denied_since(&self, mark: u64, key: OrderIdKey) -> Option<vike_model::RefusalOrderDenial> {
        let listed = self.cold.denied_orders.as_deref()?;
        let denied = listed
            .iter()
            .rev()
            .take_while(|d| d.sequence > mark)
            .find(|d| d.event.order_client_id == key)?;
        Some(denied.event.denial.unwrap_or(vike_model::RefusalOrderDenial::Unstated))
    }

    /// The key the replacement of `old` on engine `engine_index` takes: `old`'s next generation under the engine's
    /// replacement cap (`vike_model::orders::client_id::OrderIdKey::next_generation`), skipping one an earlier attempt
    /// left in use (`order_key_in_use`). `None` (a fresh mint) for a v1 id, a shape without `R`, or past the cap;
    /// `OrderRecord::replaces` links the chain either way. A pure read of the registry, so a replay core derives the
    /// same id.
    pub(crate) fn modify_successor(
        &self,
        engine_index: usize,
        old: OrderIdKey,
    ) -> Option<OrderIdKey> {
        let max_gen = self.hot.order_client_id_plans[engine_index].shape().max_gen;
        let mut key = old;
        loop {
            key = key.next_generation(max_gen)?;
            if !self.order_key_in_use(engine_index, key) {
                return Some(key);
            }
        }
    }

    /// Someone cancelled the logical order a cancel naming `key` reaches, `head` on engine `engine_index` (an operator's
    /// cancel, a batch cancel): a modify in flight on it must not place a new order after the old one is gone. Matched
    /// by the id, by the order it reaches, and on that engine by its chain's root ([`Self::modify_root`]): between the
    /// fold of a cancel-first move's `Canceled` and the boundary that places its replacement the chain has no live
    /// order, so `key` reaches only itself and the root alone names the move. There the cancel sends nothing, and what
    /// it did is said instead (`NoteCoreOrder::CancelWithdrewModify`, "nothing of this order rests"; `refusals/unheld.rs`'s
    /// `report_unheld_cancel` says no "not sent" of it).
    ///
    /// A modify whose old order's end is UNPROVEN here ([`ModifyMatch::unproven`]: one waiting for its mount or
    /// account, whose old order no pass adopted yet; a resumed one still waiting for proof) is withdrawn too (its bind,
    /// join or drive places nothing), but its withdrawal is said by no such line, and the cancel's own "NOT sent" stands:
    /// no registry holds that order, so nothing was sent to it and the order may still rest at the venue. "Nothing of
    /// this order rests" would claim an end no one saw; the "NOT sent" line names the order to cancel again once a pass
    /// adopts it, and the drive ends the modify `ModifyEnd::WithdrawnUnproven`, never `OldGone`'s "cancelled by someone
    /// else". Cold, behind the caller's [`Self::modifies_open`] read.
    #[cold]
    #[inline(never)]
    pub(crate) fn withdraw_modifies(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        head: OrderIdKey,
    ) {
        let root = self.modify_root(engine_index, key);
        let reaches_nothing =
            !self.engine(engine_index).registry.status_of(&head).is_some_and(|s| s.is_live());
        let taken = self.withdraw_taken(|_, a| a.withdrawn_by(engine_index, [key, head], root));
        if reaches_nothing {
            for (old, _) in taken.into_iter().filter(|&(_, unproven)| !unproven) {
                let (order, old) = (self.name_of_key(key), self.name_of_key(old));
                self.say_note(&NoteCoreOrder::CancelWithdrewModify { order, old });
            }
        }
    }

    /// Whether a cancel naming `key` withdraws a modify whose old order's end is proven ([`Self::withdraw_modifies`]'s
    /// match, in [`Self::open_modifies`]'s one walk), so the apply answers it: `false` for an id two engines hold,
    /// which the apply refuses first (`refuse_order_on_several_engines`), and for an unproven one, whose cancel is said
    /// NOT sent ([`Self::withdraw_modifies`] says why). Cold: an operator's cancel that reaches no live order, behind
    /// the caller's [`Self::modifies_open`] read.
    #[cold]
    #[inline(never)]
    pub(crate) fn cancel_withdraws_a_modify(&self, key: OrderIdKey) -> bool {
        if self.engines_holding_key(key).nth(1).is_some() {
            return false;
        }
        let (engine_index, head) = self.order_to_act_on(key);
        let root = self.modify_root(engine_index, key);
        self.open_modifies()
            .flatten()
            .any(|m| !m.unproven && m.withdrawn_by(engine_index, [key, head], root))
    }

    /// A cancel of a whole SCOPE withdraws every modify in flight in it: on `engines` (`None`: every engine), and on
    /// `symbol` when it names one (an order naming no symbol is on its engine's own). A mass cancel's
    /// (`apply/exit.rs`'s `lower_mass_cancel`, a market exit's cancel leg among its callers): in a cancel-first move's
    /// window the chain has no live order for it to reach, so without this the replacement is placed after it and
    /// rests. Cold, behind the caller's [`Self::modifies_open`] read.
    #[cold]
    #[inline(never)]
    pub(crate) fn withdraw_modifies_in(
        &mut self,
        engines: Option<&[usize]>,
        symbol: Option<vike_marketdata::Symbol>,
    ) {
        self.withdraw_modifies_where(|core, engine_index, _, body| {
            engines.is_none_or(|e| e.contains(&engine_index))
                && symbol.is_none_or(|s| {
                    body.symbol == s
                        || (body.symbol.is_empty() && core.engine(engine_index).symbol == s)
                })
        });
    }

    /// The ONE withdrawal of the modifies a scope takes, in flight or waiting ([`Self::withdraw_taken`]): every one not
    /// withdrawn yet whose `(core, engine index, the order it moves, the replacement's request)` passes `takes` places
    /// nothing more, and a replacement it placed is cancelled ([`Self::drive_modifies`]). How many it withdrew. A mass
    /// cancel's scope is [`Self::withdraw_modifies_in`]'s; a caller that takes orders by its own test passes that test.
    /// Cold, behind the caller's [`Self::modifies_open`] read.
    #[cold]
    #[inline(never)]
    pub(crate) fn withdraw_modifies_where(
        &mut self,
        mut takes: impl FnMut(&Self, usize, OrderIdKey, &OrderRequest) -> bool,
    ) -> usize {
        self.withdraw_taken(|core, a| takes(core, a.engine_index, a.old, a.body)).len()
    }

    /// Whether a withdrawal has a modify to take ([`Self::withdraw_taken`]): one in flight, or one waiting for its
    /// mount or account. Each withdrawing verb's one read: ONE test of the rare word, the two tables' bits.
    #[inline]
    pub(crate) fn modifies_open(&self) -> bool {
        self.rare & (RARE_MODIFIES | RARE_PENDING_MODIFIES) != 0
    }

    /// The one loop every withdrawal runs ([`Self::withdraw_modifies`]'s by the order a cancel names,
    /// [`Self::withdraw_modifies_where`]'s by a scope): each modify not withdrawn yet that `takes` passes is withdrawn,
    /// in flight ([`OrderStageModify::Withdrawn`]) or WAITING for its mount or account
    /// ([`OrderStageModify::RestoredWithdrawn`]; one whose account runs no engine here is in no scope). A waiting
    /// one rides no `Snapshot` from then on, and the bind or join that puts it in flight ends it in words, placing
    /// nothing ([`Self::drive_modifies`]). The orders they moved, each with whether its end is unproven
    /// ([`ModifyMatch::unproven`]).
    fn withdraw_taken(
        &mut self,
        mut takes: impl FnMut(&Self, ModifyMatch<'_>) -> bool,
    ) -> Vec<(OrderIdKey, bool)> {
        let in_flight = self.cold.modifies.len();
        let taken: Vec<(usize, OrderIdKey, Option<OrderIdKey>, bool)> = self
            .open_modifies()
            .enumerate()
            .filter_map(|(i, m)| {
                m.filter(|&m| takes(self, m)).map(|m| (i, m.old, m.new, m.unproven))
            })
            .collect();
        for &(i, _, new, unproven) in &taken {
            match i.checked_sub(in_flight) {
                None => {
                    let a = &mut self.cold.modifies.as_mut_slice()[i];
                    // a re-keyed one's old order still fills for the replacement's leg (`rekeyed_leg_of`)
                    let rekeyed = match a.stage {
                        OrderStageModify::Rekeyed { old_leg, new_leg, .. } => {
                            Some((old_leg, new_leg))
                        }
                        _ => None,
                    };
                    a.stage = OrderStageModify::Withdrawn { new, unproven, rekeyed };
                }
                Some(w) => {
                    let withdrawn = OrderStageModify::RestoredWithdrawn;
                    self.cold.pending_modifies.as_mut_slice()[w].1 = withdrawn;
                }
            }
        }
        taken.into_iter().map(|(_, old, _, unproven)| (old, unproven)).collect()
    }

    /// **The ONE walk of the modifies a withdrawal may take**: every one in flight, then every one WAITING for its mount
    /// or account (`CoreCold::pending_modifies`), in that order, each as its stage answers ([`OrderStageModify::matched`]);
    /// `None` for one withdrawn already and for a waiting one whose account runs no engine here (in no scope).
    /// [`Self::withdraw_taken`] and [`Self::cancel_withdraws_a_modify`] read it. Cold, behind the caller's
    /// [`Self::modifies_open`] read.
    fn open_modifies(&self) -> impl Iterator<Item = Option<ModifyMatch<'_>>> {
        let waiting = self.cold.pending_modifies.iter().map(|(m, stage)| {
            let engine_index = self.engine_index_for_route_key(m.route_key)?;
            Some(stage.matched(engine_index, (m.root, m.old), &m.request))
        });
        let in_flight = self.cold.modifies.iter().map(|a| Some(a.matched()));
        in_flight.chain(waiting).map(|m| m.filter(|m| !m.withdrawn))
    }

    /// The cancel-first modifies a `Snapshot` keeps: each whose cancel is out and whose replacement is not placed yet
    /// (`vike_execution::modify::ModifyReplace::cancelling_since`), and every one waiting for its account or its mount
    /// (`CoreCold::pending_modifies`); withdrawn ones left out (nothing is placed for them), as their stage answers
    /// ([`OrderStageModify::matched`]). Cold: snapshot cadence, an empty list while none waits.
    pub(crate) fn modify_snap(&self) -> Vec<vike_journal::JournalSnapshotOrderModify> {
        // a waiting one rides every `Snapshot` whether its account runs an engine here or not: no engine is asked of it
        let waiting = self
            .cold
            .pending_modifies
            .iter()
            .filter(|(m, stage)| !stage.matched(0, (m.root, m.old), &m.request).withdrawn);
        self.cold
            .modifies
            .iter()
            .filter(|a| {
                let m = a.matched();
                !m.withdrawn && m.new.is_none()
            })
            .filter_map(|a| {
                let since_ms = a.fsm.cancelling_since()?;
                let mount_id = match a.route {
                    ModifyRoute::Mount { index, .. } => self.hot.mount_ids.get(index),
                    ModifyRoute::Engine => a.kept_mount,
                };
                Some(vike_journal::JournalSnapshotOrderModify {
                    route_key: self.engine(a.engine_index).route_key,
                    mount_id,
                    root: a.root,
                    old: a.old,
                    request: a.body.clone(),
                    since_ms,
                    filled_at_plan: a.filled_at_plan,
                })
            })
            .chain(waiting.map(|(m, _)| m.clone()))
            .collect()
    }

    /// **Put back the cancel-first modifies a `Snapshot` kept** (`CoreConfig::restored_modifies`), each on the engine
    /// its route key names and through the door that placed its old order: the mount the restore filed it under (with
    /// the id it filed), else the mount the record names, else the engine. A replay core holds each as the live core
    /// did, on its engine when it mounts none of its mount (it lowers that mount's records there), naming the mount
    /// again in its own `Snapshot`; a LIVE boot's waits for proof its old order ended ([`Self::resume_told`]). One
    /// whose account runs no engine here yet, or (on a live core) whose mount has not mounted yet, WAITS
    /// (`CoreCold::pending_modifies`, in every `Snapshot`): that mount's bind or that account's join resumes it
    /// ([`Self::resume_pending_modifies`]). Cold: once, at assembly.
    ///
    /// One whose old order a restored flatten's take names (`CoreConfig::takes`, `OrderTakeClose::venue_orders`) was
    /// WITHDRAWN by that take, whose `OrderTakeClose` may be the journal's last word on it (a crash before the next
    /// `Snapshot`): it goes back withdrawn, so nothing is placed after the flatten and its end is said in words. Of the
    /// modifies a `Snapshot` keeps (cancel-first, its cancel out and nothing placed, or waiting: [`Self::modify_snap`]),
    /// a take names the old order only of one it withdrew: one it keeps leaves that order to the modify, watching it in
    /// its row apart from its venue orders (`OrderTakeClose::watched`, a position this law does not read).
    pub(crate) fn restore_modifies(&mut self, kept: Vec<vike_journal::JournalSnapshotOrderModify>) {
        let taken = |m: &vike_journal::JournalSnapshotOrderModify| {
            (self.hot.config.takes.iter())
                .any(|t| t.route_key == m.route_key && t.venue_orders.contains(&m.old))
        };
        let kept: Vec<_> = kept
            .into_iter()
            .map(|m| {
                let stage = if taken(&m) {
                    OrderStageModify::RestoredWithdrawn
                } else {
                    OrderStageModify::Restored { gone: false }
                };
                (m, stage)
            })
            .collect();
        self.put_back_modifies(kept);
    }

    /// [`Self::restore_modifies`]'s loop, each row with its waiting stage: one a cancel withdrew while it waited
    /// ([`Self::withdraw_taken`]) goes in flight withdrawn, for the drive to end it in words; on a live core every other
    /// one waits for proof its old order ended, a pass's proof of that end kept. Cold: at assembly, a bind and a join.
    fn put_back_modifies(
        &mut self,
        kept: Vec<(vike_journal::JournalSnapshotOrderModify, OrderStageModify)>,
    ) {
        for (m, stage) in kept {
            let engine_index = self.engine_index_for_route_key(m.route_key);
            let route = match (self.modify_route_of(m.old), m.mount_id) {
                (route @ ModifyRoute::Mount { .. }, _) => Some(route),
                (ModifyRoute::Engine, None) => Some(ModifyRoute::Engine),
                (ModifyRoute::Engine, Some(id)) => self
                    .hot
                    .mount_ids
                    .position(id)
                    .map(|index| ModifyRoute::Mount { index, id: None, rebalance: None })
                    .or(self.hot.config.replay_core.then_some(ModifyRoute::Engine)),
            };
            // the count its cancel, or a pass's read of its end, states sizes the replacement (`left_to_place`): awaited
            // from here, while it waits for its mount too (a pass before the bind notes it), and kept for an order no
            // registry holds
            if let Some(engine_index) = engine_index {
                self.engine_mut(engine_index).await_filled_at_cancel(m.old);
            }
            let (Some(engine_index), Some(route)) = (engine_index, route) else {
                self.cold.pending_modifies.with(&mut self.rare, |p| p.push((m, stage)));
                continue;
            };
            let kept_mount = m.mount_id.filter(|_| matches!(route, ModifyRoute::Engine));
            let engine = self.engine_mut(engine_index);
            if !engine.registry.contains_key(&m.old) {
                engine.await_unheld_cancel(m.old);
            }
            // a LIVE boot's resumed modify: its every end journaled at once (`OrderModify::resumed`)
            let live = !self.hot.config.replay_core;
            let stage = if stage == OrderStageModify::RestoredWithdrawn {
                OrderStageModify::Withdrawn { new: None, unproven: live, rekeyed: None }
            } else if live {
                let gone = stage == (OrderStageModify::Restored { gone: true });
                let owed = self.restore_owes(m.old);
                OrderStageModify::Resumed { owed, since: None, gone }
            } else {
                OrderStageModify::Started
            };
            let resumed = OrderModify {
                root: m.root,
                old: m.old,
                engine_index,
                route,
                body: m.request,
                filled_at_plan: m.filled_at_plan,
                fsm: ModifyReplace::begin(ModifyPlacement::CancelFirst, m.since_ms),
                stage,
                resumed: live,
                kept_mount,
            };
            self.cold.modifies.with(&mut self.rare, |modifies| modifies.push(resumed));
        }
    }

    /// **A reconcile pass on engine `engine_index` reads the old order of a modify ENDED**, in flight or waiting for its
    /// mount. A CANCELLED or EXPIRED row (a part fill, then a cancel while the node was down) states that order's FINAL
    /// filled quantity, noted as its cancel's count would be (`vike_execution::Engine::note_filled_at_cancel`), so the
    /// replacement is placed at what is left ([`Self::left_to_place`]). A FILLED row is a whole fill whatever count it
    /// states (fxcm's and okx's algo rows carry 0: sized off it, the whole replacement was placed), so the modify ends
    /// `OldFilled`, nothing placed (`vike_execution::Engine::note_filled_whole`). Any other terminal row states no
    /// fill. The rows are read as the restore named them (`restore.rs`'s translation step: a wire id, a venue's own
    /// id), so every venue's row is seen. A replay core judges no restore and so sees the raw rows: it places the size
    /// live's record states ([`Self::place_journaled_replacement`]), never one of its own. Cold: a pass while a modify
    /// is open ([`Self::modifies_open`]).
    pub(crate) fn note_modify_final_counts(
        &mut self,
        engine_index: usize,
        orders: &[vike_model::OrderStatusReport],
    ) {
        use vike_model::OrderStatus;
        for row in orders.iter() {
            let whole = match row.status {
                OrderStatus::Filled => true,
                OrderStatus::Canceled | OrderStatus::Expired => false,
                _ => continue,
            };
            let Some(key) = row.order_client_id else { continue };
            let in_flight =
                self.cold.modifies.iter().any(|a| a.engine_index == engine_index && a.old == key);
            let waiting = || {
                self.cold.pending_modifies.iter().any(|(m, _)| {
                    m.old == key
                        && self.engine_index_for_route_key(m.route_key) == Some(engine_index)
                })
            };
            if !(in_flight || waiting()) {
                continue;
            }
            let engine = self.engine_mut(engine_index);
            if whole {
                engine.note_filled_whole(key);
            } else {
                engine.note_filled_at_cancel(key, row.filled_qty);
            }
        }
    }

    /// Whether the boot restore still owes a verdict on the order keyed `key`: an entry of the ownership file's
    /// restored orders NOT JUDGED yet (a mounted slot's, or of a mount not mounted yet) that no pass has found gone or
    /// filled (`restore.rs`), by the key its line was given where the file loaded.
    fn restore_owes(&self, key: OrderIdKey) -> bool {
        self.cold.restored_orders.get(key).is_some_and(|(_, s)| s.matched() == RARE_RESTORED_ORDERS)
    }

    /// **Has a RESUMED modify's old order PROVABLY ended?** ([`OrderStageModify::Resumed`]), asked at each boundary until it
    /// has. The replacement goes out only on proof, never beside an order that may still rest:
    /// - the registry holds the order (its account's pass adopted it, or a paper book rested it again): the machine
    ///   reads it from here, and while it still rests its cancel is sent again (the process the restart cut may not
    ///   have sent it);
    /// - at the first boundary otherwise, its cancel is sent again to the account's client
    ///   ([`Self::cancel_unheld`]), and the venue's answer is kept (`vike_execution::Engine::unheld_cancel`);
    /// - the venue answered with a whole fill, or a pass read it FILLED, whatever count its row states: the modify ends
    ///   `OldFilled`;
    /// - its final filled quantity is stated (the cancel's answer, or a pass's cancelled or expired row of it, read as
    ///   the restore named it: [`Self::note_modify_final_counts`]), which is its end too: the replacement is placed at
    ///   what is LEFT ([`Self::left_to_place`], from the `filled_at_plan` the `Snapshot` kept);
    /// - it traded by a size no count states (a pass found it filled while down, part or whole; a partial fill): it
    ///   waits for its cancel's answer, which may state the count; an answer that states none, or none past
    ///   [`RESUME_GIVE_UP_MS`], ends the modify `ResumeUnconfirmed`, nothing placed, never in a whole fill's words;
    /// - a pass proved it GONE (a terminal report, or quiet passes of a kind its client lists: the stage's
    ///   `gone`, set by [`Self::prove_old_gone`]): the replacement is placed;
    /// - the venue answered the cancel with its end, stating no count (done, or "no such order" settled by the bridge,
    ///   which reads so even for an order that filled while down): placed only once a pass found it absent and its
    ///   client lists its kind (`OrderStageRestore::Unproven`'s `kind_listed`); while the restore owes its verdict it waits, and
    ///   one the restore owes no verdict on ends `ResumeUnconfirmed`;
    /// - a pass found it absent but its client cannot list its kind (a stop on aster, a take-profit on oanda), or it
    ///   left the restore's tables with no verdict (a released operator's stop, an unmount): nothing can prove its end,
    ///   so the modify ends `ResumeUnconfirmed` and nothing is placed;
    /// - while the restore still owes its verdict, the modify waits, for as long as the restore takes; one the restore
    ///   never owed ends `ResumeUnconfirmed` past [`RESUME_GIVE_UP_MS`] from the first boundary.
    ///
    /// Every end is journaled at once (`OrderModify::resumed`).
    ///
    /// Cold: per boundary while a resumed modify waits; the restore's verdicts are asked by its old order's key.
    fn resume_told(&mut self, a: &mut OrderModify, now: i64) -> ResumeTold {
        let OrderStageModify::Resumed { owed, since, gone } = &mut a.stage else {
            return ResumeTold::Told;
        };
        let first = since.is_none();
        let since = *since.get_or_insert(now);
        let (owed, gone) = (*owed, *gone);
        let engine_index = a.engine_index;
        let status = ModifyOrderStatus::of(self.engine(engine_index).registry.status_of(&a.old));
        if status != ModifyOrderStatus::Unknown {
            if matches!(
                status,
                ModifyOrderStatus::Pending | ModifyOrderStatus::Resting | ModifyOrderStatus::Partly
            ) {
                self.engine_mut(engine_index).cancel_order_with_intent(
                    a.old,
                    OrderCancelIntent::Unspecified,
                    CancelCause::User,
                );
                self.pump_client();
            }
            return self.resume_settled(a, now, ResumeTold::Told);
        }
        if first {
            self.cancel_unheld(engine_index, a.old, a.body.symbol);
        }
        let told = self.engine(engine_index).unheld_cancel(&a.old);
        let unconfirmed = ResumeTold::Ended(ModifyEnd::ResumeUnconfirmed);
        let timed_out = now.saturating_sub(since) > RESUME_GIVE_UP_MS;
        if told.end == Some(vike_model::OrderStatus::Filled)
            || self.engine(engine_index).filled_whole(&a.old)
        {
            return self.resume_settled(a, now, ResumeTold::Ended(ModifyEnd::OldFilled));
        }
        // its final filled quantity, as its cancel's answer or a pass's cancelled or expired row of it states it:
        // either is its end, and what is left of it is placed (`left_to_place`)
        if self.engine(engine_index).filled_at_cancel(&a.old).is_some() {
            return self.resume_settled(a, now, ResumeTold::Told);
        }
        // it traded, part or whole, by a size no count states: its cancel's answer may still state one; past it,
        // nothing can size what is left
        let spent = self.spent_filled_of_key(a.old);
        if spent || told.traded {
            if told.end.is_some() || timed_out {
                return self.resume_settled(a, now, unconfirmed);
            }
            return ResumeTold::Waits;
        }
        if gone {
            return self.resume_settled(a, now, ResumeTold::Told);
        }
        // An answer that states no count proves its end only once a pass has judged the order absent, of a kind its
        // client lists: "no such order" reads as a cancel even of an order that filled while down.
        let kind_listed = match self.unproven_of_key(a.old) {
            Some(&OrderStageRestore::Unproven { kind_listed, .. }) => Some(kind_listed),
            _ => None,
        };
        match kind_listed {
            Some(false) => return self.resume_settled(a, now, unconfirmed),
            Some(true) if told.end.is_some() => {
                return self.resume_settled(a, now, ResumeTold::Told);
            }
            _ => {}
        }
        if self.restore_owes(a.old) {
            return ResumeTold::Waits;
        }
        if owed || told.end.is_some() || timed_out {
            return self.resume_settled(a, now, unconfirmed);
        }
        ResumeTold::Waits
    }

    /// A resumed modify leaves its wait with `told`: its proof is forgotten with its stage (now
    /// [`OrderStageModify::Started`]), and its machine reads the registry from `now` (its cancel's wait counted
    /// from the boundary that settled it, not from the process the restart cut). Cold: once per resumed modify.
    fn resume_settled(&mut self, a: &mut OrderModify, now: i64, told: ResumeTold) -> ResumeTold {
        a.stage = OrderStageModify::Started;
        a.fsm = ModifyReplace::begin(ModifyPlacement::CancelFirst, now);
        told
    }

    /// **A pass proved the order keyed `key` GONE** (`restore.rs`'s `restore_gone`): the proof is kept in the stage of
    /// the modify whose OLD order it is, waiting for proof in flight ([`OrderStageModify::Resumed`]) or for its
    /// mount or account ([`OrderStageModify::Restored`], which its resume carries on), and of no other modify. A
    /// withdrawn one places nothing and keeps no proof. Cold: a pass's gone order while a modify is open.
    pub(crate) fn prove_old_gone(&mut self, key: OrderIdKey) {
        for a in self.cold.modifies.as_mut_slice() {
            if a.old == key
                && let OrderStageModify::Resumed { gone, .. } = &mut a.stage
            {
                *gone = true;
            }
        }
        for (m, stage) in self.cold.pending_modifies.as_mut_slice() {
            if m.old == key
                && let OrderStageModify::Restored { gone } = stage
            {
                *gone = true;
            }
        }
    }

    /// **The book's leg a modify's OLD order now fills**: the replacement's, `new_leg`, once a new-first modify re-keyed
    /// the leg `old_leg` to it ([`OrderStageModify::Rekeyed`], and a withdrawn one that was, `Withdrawn`'s `rekeyed`).
    /// The old order still rests until its cancel is answered and may fill meanwhile: that fill drives the
    /// replacement's leg at once (`apply/contingency.rs`'s `drive_contingency`), what of it the leg has not been driven
    /// by yet. `None` for an order no modify re-keyed. Cold: asked by the contingency classifier and drive only while a
    /// modify is in flight (`RARE_MODIFIES`).
    pub(crate) fn rekeyed_leg_of(&self, leg: OrderCoreId) -> Option<OrderCoreId> {
        self.cold.modifies.iter().find_map(|a| {
            let (old_leg, new_leg) = match a.stage {
                OrderStageModify::Rekeyed { old_leg, new_leg, .. }
                | OrderStageModify::Withdrawn { rekeyed: Some((old_leg, new_leg)), .. } => {
                    (old_leg, new_leg)
                }
                _ => return None,
            };
            (old_leg == leg).then_some(new_leg)
        })
    }

    /// **Send the cancel of an order no registry holds** (a resumed modify's old order: the process the restart cut may
    /// not have sent it) through its account's client, as `recon cancel` does (`refusals/unheld.rs`'s
    /// `cancel_reconcile_order`): the client told the order's symbol first where that pair is true
    /// (`row_symbol_is_taught`; a per-symbol router sends an unknown id's cancel to the mounted symbol, whose "unknown
    /// order" would be no answer), and the venue's answer kept (`vike_execution::Engine::unheld_cancel`). A paper book
    /// holds no venue order, so nothing is sent to one. A flatten's take sends it for a waiting modify it withdrew,
    /// which will never send it (`watchdog/closes.rs`'s `take_resting_closes`). Cold: once per resumed modify, and once
    /// per waiting one a take withdrew.
    pub(crate) fn cancel_unheld(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        symbol: vike_marketdata::Symbol,
    ) {
        if self.engine(engine_index).tier == vike_model::AccountTier::Paper {
            return;
        }
        if crate::runtime::refusals::row_symbol_is_taught(self.engine(engine_index).venue) {
            let engine = self.engine_mut(engine_index);
            let taught = vike_execution::RestoredOrder::new(key, symbol.to_string());
            engine.client.adopt_restored(&[taught], engine.registry.sessions());
        }
        let engine = self.engine_mut(engine_index);
        // A cancel leaves even when the journal could not record it (decision 0279's addendum of 2026-11-23).
        let _ = engine.fence_send();
        engine.await_unheld_cancel(key);
        let sent =
            engine.client.cancel(key, engine.registry.sessions(), OrderCancelIntent::Unspecified);
        if let Err(why) = sent {
            tracing::warn!(target: "vike_core::core", old = %self.key_shown(key), why = %why,
                "a resumed modify's cancel was not sent: nothing is placed until its old order's end is proved");
        }
        self.pump_client();
    }

    /// **Resume the modifies that waited for an account or a mount** (`CoreCold::pending_modifies`): at a mount's bind
    /// and an account's join, each is offered again to [`Self::put_back_modifies`], which holds back whatever still
    /// cannot run. One bit test on every other core (`RARE_PENDING_MODIFIES`).
    pub(crate) fn resume_pending_modifies(&mut self) {
        if self.rare & RARE_PENDING_MODIFIES == 0 {
            return;
        }
        let pending = self.cold.pending_modifies.with(&mut self.rare, std::mem::take);
        self.put_back_modifies(pending);
    }

    /// **The modifies mount `mount` left waiting are dropped at its unmount**, each said in words
    /// (`NoteCoreRestore::ModifyDropped`): nothing will place their replacements, and a later mount of the same id must
    /// not place one for a strategy that was taken down. The drop is journaled at once, as every end of a kept modify
    /// is ([`Self::drive_modifies`]): a `Snapshot` without them (the unmount's last step, so it holds the unmount
    /// whole). A refold from the `Snapshot` before it would bring them back: its replay core holds each in flight on
    /// its engine (it mounts none of that mount) and names the mount again in its own `Snapshot`. Cold: an unmount.
    pub(crate) fn drop_pending_modifies_of(&mut self, mount: vike_model::MountId) {
        if self.rare & RARE_PENDING_MODIFIES == 0 {
            return;
        }
        let (dropped, kept): (Vec<_>, Vec<_>) = self
            .cold
            .pending_modifies
            .with(&mut self.rare, std::mem::take)
            .into_iter()
            .partition(|(m, _)| m.mount_id == Some(mount));
        self.cold.pending_modifies.with(&mut self.rare, |p| *p = kept);
        if dropped.is_empty() {
            return;
        }
        for (m, _) in dropped {
            if let Some(engine_index) = self.engine_index_for_route_key(m.route_key) {
                let engine = self.engine_mut(engine_index);
                engine.release_filled_at_cancel(m.old);
                // a take that withdrew it may have sent its unheld cancel (`cancel_unheld`)
                engine.forget_unheld_cancel(m.old);
            }
            let note = NoteCoreRestore::ModifyDropped { mount, old: self.name_of_key(m.old) };
            tracing::warn!(target: "vike_core::core", "{note}");
            self.say_restore(note);
        }
        // a no-op on a core with no journal (a replay core's)
        self.write_snap_after_delivery(self.hot.engine.now_ms);
    }

    /// The drain-loop boundary's driver: advance every modify in flight one pass. The caller has
    /// gated on `!self.modifies.is_empty()`. A replay core places no replacement here (module doc).
    ///
    /// A modify this pass GAVE UP on (its cancel unanswered past `CANCEL_GIVE_UP_MS`, or a resumed one's end unproven)
    /// ended on this core's clock, at a boundary no journaled record may have driven, and a refold would decide again on
    /// ITS clock, the last record's stamp: the venue's late `Canceled` reads the old order gone, and the next boot places
    /// the replacement live abandoned. A RESUMED modify's every end is as unsafe to refold (`OrderModify::resumed`):
    /// a replay core holds no order a pass adopted, nor the counts the restore's translation read. So each is
    /// journaled: a `Snapshot` without the modify, before any later record (`write_snap`: framed at the next append; a
    /// no-op on a core with no journal, a replay core's).
    ///
    /// `#[cold]`, out of line: a pass only while a cancel-then-new modify is in flight. Inlined into every history
    /// run's loop, its body set that loop's registers (F0 2026-12-22, out of line: `tick-core-msg-streams` -3 instr a
    /// quote, `tick-core-msg` -3).
    #[cold]
    #[inline(never)]
    pub(crate) fn drive_modifies(&mut self, now: i64) {
        let may_place = !self.hot.config.replay_core;
        let mut modifies = self.cold.modifies.with(&mut self.rare, std::mem::take);
        modifies.retain_mut(|a| !self.drive_one(a, now, may_place, None));
        // a modify started while these ran (none can: begin_replace is a command) would be kept
        self.cold.modifies.with(&mut self.rare, |started| {
            modifies.append(started);
            *started = modifies;
        });
        if std::mem::take(&mut self.cold.modify_gave_up) {
            self.write_snap(now);
        }
    }

    /// REPLAY core: the journal's record of the replacement of `old` (its `MintedSubmit` naming the order
    /// it `replaces`, re-applied by `crates/vike-core/src/replay/refold.rs`'s `replay_tail`) places it HERE,
    /// at that record's stamp `now` and its size `qty`, as the live boundary did: the same pass over that one modify,
    /// allowed to place. The size is the record's, never sized again ([`Self::left_to_place`]): live sized it off
    /// counts a replay core may not see (a row the restore translated, an order a pass adopted). A replacement
    /// already placed (new-first, inside the Modify) is left alone. `false` when no modify of `old` is in flight.
    pub(crate) fn place_journaled_replacement(
        &mut self,
        old: OrderIdKey,
        now: i64,
        qty: f64,
    ) -> bool {
        let Some(i) = self.cold.modifies.iter().position(|a| a.old == old) else { return false };
        let mut a = self.cold.modifies.with(&mut self.rare, |modifies| modifies.remove(i));
        if a.replacement().is_some() || !self.drive_one(&mut a, now, true, Some(qty)) {
            self.cold.modifies.with(&mut self.rare, |modifies| modifies.insert(i, a));
        }
        true
    }

    /// One pass over one modify; `true` when it has ended. `may_place: false` (a replay core's own
    /// boundary) leaves a modify that would place its replacement now exactly as it was. A replacement placed goes at
    /// `journaled`, the size the journal's record states, else at what is left ([`Self::left_to_place`]).
    fn drive_one(
        &mut self,
        a: &mut OrderModify,
        now: i64,
        may_place: bool,
        journaled: Option<f64>,
    ) -> bool {
        let engine_index = a.engine_index;
        let status = |this: &Self, key: OrderIdKey| {
            ModifyOrderStatus::of(this.engine(engine_index).registry.status_of(&key))
        };
        let ModifyMatch { new, waits, unproven, withdrawn, .. } = a.matched();
        if withdrawn {
            self.hot.dirty = true;
            // a replacement whose cancel is already out (a flatten's take sent it) is not cancelled twice
            if let Some(n) = new
                && !self.cancel_out(engine_index, n)
            {
                self.engine_mut(engine_index).cancel_order_with_intent(
                    n,
                    OrderCancelIntent::Unspecified,
                    CancelCause::User,
                );
            }
            self.pump_client();
            // its old order's end unproven (`ModifyMatch::unproven`): no one saw it cancelled, a pass will tell; a
            // waiting modify's proof dies with its stage
            let end = if unproven { ModifyEnd::WithdrawnUnproven } else { ModifyEnd::OldGone };
            self.finish_modify(a, end, None, now);
            return true;
        }
        if waits.is_some() {
            match self.resume_told(a, now) {
                ResumeTold::Told => {}
                // nothing moved: nothing to publish
                ResumeTold::Waits => return false,
                ResumeTold::Ended(end) => {
                    self.hot.dirty = true;
                    self.finish_modify(a, end, None, now);
                    return true;
                }
            }
        }
        self.hot.dirty = true; // the registry and the notes may move: publish them
        let old = status(self, a.old);
        let new = a.replacement().map_or(ModifyOrderStatus::Unknown, |n| status(self, n));
        if a.fsm.take_cancel_advisory(now) && self.keeps_recent() {
            let (root, old) = (self.name_of_key(a.root), self.name_of_key(a.old));
            self.say_note(&NoteCoreOrder::ModifyCancelUnconfirmedYet { root, old });
        }
        let before = a.fsm.clone();
        let step = a.fsm.step(old, new, now);
        // The cancel-first replacement is sized NOW, never at the plan (`left_to_place`), unless the journal's record
        // states the size live placed. Nothing to place ends the modify, placing nothing: on a replay core too, at its
        // own boundary (it sees no count live did not: never more filled than live read).
        let sizes = step.send == ModifyAct::SubmitNew && journaled.is_none();
        let left = match sizes.then(|| self.left_to_place(a)) {
            Some(Err(end)) => {
                self.finish_modify(a, end, None, now);
                return true;
            }
            left => left.and_then(Result::ok),
        };
        if step.send == ModifyAct::SubmitNew && !may_place {
            a.fsm = before; // the journal's record places it (`place_journaled_replacement`)
            return false;
        }
        let mut end = step.end;
        // our gate's denial of the replacement, carried to the ending's words (`place_replacement`)
        let mut denied = None;
        match step.send {
            ModifyAct::Nothing => {}
            ModifyAct::SubmitNew => {
                a.body.qty = journaled.or(left).unwrap_or(a.body.qty);
                if let Err(denial) = self.place_replacement(a, now) {
                    end = Some(ModifyEnd::NewRefused { old_stands: false });
                    denied = denial;
                }
            }
            ModifyAct::CancelOld => {
                // The replacement is ANSWERED and the old stop is about to go: from here the bracket's
                // book keys the leg by the replacement, so a take-profit fill cancels the stop that is
                // in force. Not before: until it is answered the new order may be refused, and a
                // refusal of a book member reads as "the protective exit died unfilled".
                if step.end.is_none()
                    && self.rare & RARE_CONTINGENCY != 0
                    && let Some(n) = a.replacement()
                    && let Some(old) = self.number_of_key(Some(engine_index), a.old)
                    && let Some(new) = self.number_of_key(Some(engine_index), n)
                {
                    self.cold.contingency.with(&mut self.rare, |c| c.rename(old, new));
                    self.cold.ouo.rekey(old, new);
                    // the book's leg is the replacement from here: the old order's later fills drive it
                    if self.cold.contingency.contains(new) {
                        a.stage = OrderStageModify::Rekeyed { new: n, old_leg: old, new_leg: new };
                    }
                }
                // new-first, the replacement ended while the old order's cancel is still unanswered (`NewGone` from
                // `Cancelling`): no second cancel; one the venue refused is no longer out, so it is sent again
                if !self.cancel_out(engine_index, a.old) {
                    self.engine_mut(engine_index).cancel_order_with_intent(
                        a.old,
                        OrderCancelIntent::Unspecified,
                        CancelCause::User,
                    );
                }
            }
            ModifyAct::CancelNew => {
                if let Some(n) = a.replacement() {
                    self.engine_mut(engine_index).cancel_order_with_intent(
                        n,
                        OrderCancelIntent::Unspecified,
                        CancelCause::User,
                    );
                }
            }
        }
        if step.send != ModifyAct::Nothing {
            // fold the events an in-process client (the paper exchange) queued for what was just sent
            self.pump_client();
        }
        match end {
            Some(end) => {
                self.finish_modify(a, end, denied, now);
                true
            }
            None => false,
        }
    }

    /// **The size a cancel-first replacement is placed at**: what the modify asked for (`body`, sized when it was
    /// planned) less every fill the old order took since the plan (`filled_at_plan`), floored to the symbol's lot. The
    /// old order's fills are `Engine::final_filled`: the LARGER of the registry's folded `filled_qty` and the final filled
    /// quantity its venue's cancel answer stated (binance's and aster's `executedQty`/`z`, the read-back of a lost cancel
    /// answer included; a reconcile pass's cancelled or expired row of it too, [`Self::note_modify_final_counts`], whose
    /// FILLED row ends the modify `OldFilled` whatever its count), stated by this
    /// modify's own cancel alone (`Engine::forget_filled_at_cancel` at its start): a
    /// fill that beat the cancel is so never placed again, folded before the `Canceled`, after it in the same batch, or
    /// after it in a later batch, where the registry drops it (on binance an unflagged take-profit of a long 8, 3 filled,
    /// moved, 2 more filled in the cancel: placed at 5 it left the book SHORT 2). A replay core never places the size
    /// this reads: it places the size the replacement's `MintedSubmit` states ([`Self::place_journaled_replacement`]),
    /// since a count live read may come from what no record carries (an adopted order's report, a row the restore
    /// translated). `body` unchanged while nothing filled since the plan. `Err(ModifyEnd::NothingLeft)` when what is
    /// left is nothing or floors to no whole lot: nothing is placed, and no zero size reaches the submit path. Any other
    /// size goes to the submit path's gate like every send, so a remainder under the venue's minimum size is judged by
    /// the gate's own law (a pure reduce passes it), and a refusal ends the modify on the refused-replacement path.
    /// Cold: once per drive of a cancel-first modify whose old order is gone.
    ///
    /// shortcut: a venue whose cancel answer states no final filled quantity (oanda's, polymarket's) is sized from the
    /// folded fills alone, so a fill it reports after its `Canceled` is placed again; give its bridge the count
    /// (`OrderCancelAck::stating_filled`) if one is seen to.
    fn left_to_place(&self, a: &OrderModify) -> Result<f64, ModifyEnd> {
        let engine = self.engine(a.engine_index);
        // a pass read it FILLED: a whole fill, whatever count its row states (`note_modify_final_counts`)
        if engine.filled_whole(&a.old) {
            return Err(ModifyEnd::OldFilled);
        }
        // the registry's count while it holds the order, the plan's once it has dropped it
        let folded = engine.registry.get(&a.old).map_or(a.filled_at_plan, |mo| mo.filled_qty);
        let filled = engine.final_filled(&a.old, folded);
        if filled <= a.filled_at_plan {
            return Ok(a.body.qty);
        }
        // a quantity as the ending's words name it, the subtractions' f64 noise rounded off
        let shown = |q: f64| (q * 1e12).round() / 1e12;
        let left = a.body.qty - (filled - a.filled_at_plan);
        if left <= a.body.qty * 1e-9 {
            return Err(ModifyEnd::NothingLeft { filled: shown(filled) });
        }
        let lot = engine.gate.limits.grid_for(a.body.symbol).lot_size.unwrap_or(0.0);
        // a billionth of a lot over, so a size f64 left a few ulps under a whole lot keeps it
        let placed = vike_model::floor_to_step(left + lot * 1e-9, lot);
        if placed <= 0.0 {
            return Err(ModifyEnd::NothingLeft { filled: shown(filled) });
        }
        // the venue's minimum size is the gate's law: the submit path judges what is placed
        Ok(placed)
    }

    /// A modify has ended: tell the operator in words, put the bracket's book right, and leave the old
    /// order standing wherever it can. `denied`: our gate's typed denial of the replacement, handed on by the
    /// placement that met it ([`Self::place_replacement`]).
    fn finish_modify(
        &mut self,
        a: &OrderModify,
        end: ModifyEnd,
        denied: Option<vike_model::RefusalOrderDenial>,
        now: i64,
    ) {
        let engine = self.engine_mut(a.engine_index);
        engine.release_filled_at_cancel(a.old);
        engine.forget_unheld_cancel(a.old);
        // the clock's decision, and any end of a resumed modify (`OrderModify::resumed`), journaled by the drive
        // (`drive_modifies`)
        self.cold.modify_gave_up |=
            matches!(end, ModifyEnd::CancelUnconfirmed | ModifyEnd::ResumeUnconfirmed) || a.resumed;
        let replacement = a.replacement();
        // the two ids as the operator's words name them (rendered for the words alone)
        let (old_id, new_id) =
            (self.name_of_key(a.old), self.name_of_key(replacement.unwrap_or(OrderIdKey::EMPTY)));
        // a replacement refused with a TYPED error ends in the catalog value that carries it (a screen says it in the
        // words this ending always had), every other failed ending in its own (`ModifyEnd::ending`); the words below
        // only for the log
        let typed = replacement
            .and_then(|n| {
                let inner = self.engine(a.engine_index).rejection(&n)?.code();
                end.refusal((old_id.as_str(), new_id.as_str()), inner, None, denied)
            })
            .or_else(|| end.ending((old_id.as_str(), new_id.as_str()), denied));
        let words = match &typed {
            Some(refusal) => refusal.to_string(),
            None => end.words(old_id.as_str(), new_id.as_str(), None, denied),
        };
        // A bracket leg is re-keyed to the replacement once it is answered (`ModifyAct::CancelOld`, above). The
        // book follows the LOGICAL leg: driven as the terminal the leg really had when the modify ends
        // with it gone. Before the re-key the old order is still the book's leg and its own events
        // drove the book, so there is nothing to put right.
        // the two orders' numbers, asked only while the book or the OUO counts hold something
        let keeps = self.rare & RARE_CONTINGENCY != 0 || !self.cold.ouo.is_empty();
        let old_leg = keeps.then(|| self.number_of_key(Some(a.engine_index), a.old)).flatten();
        let new_leg = replacement
            .filter(|_| keeps)
            .and_then(|n| self.number_of_key(Some(a.engine_index), n))
            .filter(|&l| self.cold.contingency.contains(l));
        if let Some(new) = new_leg {
            // The old order's fills after the re-key drove this leg as they landed (`rekeyed_leg_of`, read by
            // `drive_contingency`), each counted driven: only what of them was not driven yet is driven now, so no
            // fill is spent twice.
            let (filled, px) = self
                .engine(a.engine_index)
                .registry
                .get(&a.old)
                .map_or((0.0, 0.0), |mo| (mo.filled_qty, mo.average_fill_price));
            let undriven = match old_leg {
                Some(old) => self.cold.ouo.undriven(old, filled),
                None => filled.max(0.0),
            };
            match end {
                ModifyEnd::OldFilled | ModifyEnd::NothingLeft { .. } => {
                    self.drive_contingency_on_fill(new, undriven, px, true, now)
                }
                ModifyEnd::OldGone | ModifyEnd::NewGone | ModifyEnd::BothGone => {
                    if undriven > 1e-12 {
                        self.drive_contingency_on_fill(new, undriven, px, false, now);
                    }
                    self.drive_contingency_on_terminal(new);
                }
                ModifyEnd::Replaced
                | ModifyEnd::OldNotCancelled
                | ModifyEnd::CancelUnconfirmed
                | ModifyEnd::ResumeUnconfirmed
                | ModifyEnd::WithdrawnUnproven
                | ModifyEnd::NewRefused { .. }
                | ModifyEnd::NewSilent { .. } => {
                    if undriven > 1e-12 {
                        self.drive_contingency_on_fill(new, undriven, px, false, now);
                    }
                }
            }
        }
        if !end.old_stands()
            && let Some(old) = old_leg
        {
            self.cold.ouo.forget_order(old);
        }
        // An OUO leg's size moved again while this modify was in flight: one more resize, to it.
        self.resize_after_modify(a.engine_index, a.old, replacement, now);
        // The old order stands: the strategy's id names it again (it moved to the replacement when that was
        // placed, and the replacement's refusal retires the id from IT).
        if end.old_stands()
            && let ModifyRoute::Mount { index, id: Some(id), rebalance } = &a.route
            && end != ModifyEnd::OldNotCancelled
        {
            // its number (a mount's order was numbered at its lowering); one the core never numbered is interned
            let old = match self.number_of_key(Some(a.engine_index), a.old) {
                Some(old) => old,
                None => self.intern_order_key(Some(a.engine_index), a.old, &old_id),
            };
            if let Some(replaced) = self.hot.orders.file_id(old, *index, *id) {
                self.release_order(replaced);
            }
            if let Some(rebalance) = *rebalance {
                self.hot.orders.file_rebalance(&mut self.rare, old, rebalance);
            }
        }
        if end.succeeded() {
            tracing::info!(target: "vike_core::core", root = %self.key_shown(a.root), old = %old_id, new = %new_id, "modify: {words}");
            let root = self.name_of_key(a.root);
            self.say_note(&NoteCoreOrder::ModifyReplaced { root, old: old_id, new: new_id });
            return;
        }
        // A failed cancel-then-new is a NON-terminal rejection of the modify, on the order that still stands
        // (or, when none does, on the name the operator used), never a silent loss.
        let on = if end.old_stands() { a.old } else { a.root };
        // A replacement our gate denied is heard `ModifyDenied` with that typed denial (decision 0305, verdict 7), but
        // only where the old order STANDS: `ModifyDenied` says the order keeps its terms. Gone (cancel-first), the
        // words say GONE and the mount hears the replacement's own `Denied` under its id.
        let denial = denied.filter(|_| end.old_stands());
        let error = typed.map(|refusal| refusal.error_code());
        self.refuse_modify_as(a.engine_index, on, (words, error), now, denial);
    }
}

/// The cancel-then-new's note of `root`, naming the price a modify of the replacement's kind moves
/// (`vike_model::modified_price_is_trigger`): a limit's price; a stop-limit's or a take-profit's LIMIT, with
/// the trigger it keeps beside it; every other kind's trigger. `order ls` shows the limit price column and
/// never a trigger, so the line carries the trigger wherever there is one; `mode` is what the venue does.
fn replacement_note(
    root: OrderClientId,
    body: &OrderRequest,
    mode: vike_venues::venue_modify_mode::NoteVenuesModifyMode,
) -> NoteCoreOrder {
    let qty = body.qty;
    match body.order_type {
        vike_model::OrderType::Limit => NoteCoreOrder::ModifyBegunLimit {
            root,
            price: NoteCoreFigure::of(body.price),
            qty,
            mode,
        },
        vike_model::OrderType::StopLimit | vike_model::OrderType::TakeProfit => {
            NoteCoreOrder::ModifyBegunStopLimit {
                root,
                limit: NoteCoreFigure::of(body.price),
                trigger: NoteCoreFigure::of(body.trigger_price),
                qty,
                mode,
            }
        }
        _ => NoteCoreOrder::ModifyBegunTrigger {
            root,
            trigger: NoteCoreFigure::of(body.trigger_price),
            qty,
            mode,
        },
    }
}

#[path = "modify_rest.rs"]
pub(crate) mod rest;

#[cfg(test)]
#[path = "modify_tests.rs"]
mod replacement_tests;
