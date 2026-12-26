//! The modify role's root page: its contract (below), the types a modify is held and found in (`ModifyRoute`,
//! `OrderModify`, `OrderStageModify`, `ModifyMatch`, `OrderLocation`) and what rests at the venue in each step
//! (`rest`, `modify_rest.rs`). The steps a cancel or a modify by text takes on the backtest path (`order_location`,
//! `core_holds_key`, `modify_resting`): `crates/vike-core/src/runtime/hot/modify.rs`; the cancel-then-new machinery,
//! the withdrawals, the restore and every rare answer: `crates/vike-core/src/runtime/cold/modify.rs`.
//!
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
use vike_execution::modify::ModifyReplace;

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
    pub(in crate::runtime) root: OrderIdKey,
    /// The live order being replaced.
    pub(in crate::runtime) old: OrderIdKey,
    /// The engine both orders rest on.
    pub(in crate::runtime) engine_index: usize,
    pub(in crate::runtime) route: ModifyRoute,
    /// The replacement as it was PLANNED: no order client id yet, no contingency links. A cancel-first one is placed at
    /// this size less every fill the old order took since the plan ([`CoreThread::left_to_place`]).
    pub(in crate::runtime) body: OrderRequest,
    /// What the old order had filled when `body` was planned.
    pub(in crate::runtime) filled_at_plan: f64,
    pub(in crate::runtime) fsm: ModifyReplace,
    /// Where it stands in the core's process ([`OrderStageModify`]).
    pub(in crate::runtime) stage: OrderStageModify,
    /// Its ORIGIN: a modify a `Snapshot` kept, resumed by a LIVE boot ([`CoreThread::restore_modifies`]), whose every
    /// end is journaled at once ([`CoreThread::drive_modifies`]): a replay core may hold its old order otherwise or not
    /// at all (a pass's adoption is no record), so it never decides that end. `false`: begun here, or a replay core's.
    pub(in crate::runtime) resumed: bool,
    /// The mount a `Snapshot` named for a modify this core holds on its engine, mounting none of it (a replay core of a
    /// session whose mounts' records it lowers on the engine): its own `Snapshot` names that mount again.
    pub(in crate::runtime) kept_mount: Option<vike_model::MountId>,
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
    /// leg at once (`cold/contingency.rs`'s `drive_contingency`).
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

/// What a walk reads of a modify ([`OrderStageModify::matched`]): one in flight, or one a `Snapshot` kept that waits for
/// its mount or account (`CoreCold::pending_modifies`, on the engine its route key names, nothing placed for it yet).
#[derive(Clone, Copy)]
pub(in crate::runtime) struct ModifyMatch<'a> {
    pub(in crate::runtime) engine_index: usize,
    pub(in crate::runtime) root: OrderIdKey,
    pub(in crate::runtime) old: OrderIdKey,
    /// Its replacement, once placed: what of it rests at the venue.
    pub(in crate::runtime) new: Option<OrderIdKey>,
    pub(in crate::runtime) body: &'a OrderRequest,
    /// `Some(resent)` while it waits for its mount or account or for proof its old order ended: nothing is placed
    /// before that proof, and `resent` says whether this process has sent that order's cancel again.
    pub(in crate::runtime) waits: Option<bool>,
    /// Its old order's end is unproven here: a waiting one's (no pass adopted it yet), a resumed one's still waiting
    /// for proof ([`OrderStageModify::Resumed`]), a withdrawn one's that was. A cancel that reaches no live order
    /// does not show it gone, so such a withdrawal is said by no "nothing of this order rests"
    /// ([`CoreThread::withdraw_modifies`]).
    pub(in crate::runtime) unproven: bool,
    /// A cancel withdrew it: no walk takes it again, no `Snapshot` keeps it, and the drive (or the bind) ends it.
    pub(in crate::runtime) withdrawn: bool,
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

#[path = "modify_rest.rs"]
pub(crate) mod rest;
