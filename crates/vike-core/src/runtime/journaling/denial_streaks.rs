//! The denial types' page of the `journaling` role: the contract (below) and the types the core's state and the drain
//! name (`DenialStreak`, `DenialLog`, `DenialCandidate`, `DenialStage`, `DenialMarks`, the window and the range). Its
//! code: `crates/vike-core/src/runtime/cold/denial_streaks.rs` (the counting, behind `RARE_JOURNAL`) and
//! `crates/vike-core/src/runtime/hot/journaling.rs` (the `DenialMarks` drop, on every strategy order of a usual run).
//! **Repeated DENIALS of one strategy order are counted, not journaled one by one** (journal format 35, agreed
//! 2026-11-24). A strategy that re-sends an order the pre-trade gate keeps refusing (the production box: a quote over
//! `max_account_exposure` every ~13 ms, 832,810 denials in 29 h, ~0.4 GB/h of journal) wrote three records per denial:
//! its `StrategySubmit`, its `MintedSubmit` and the `Denied` `ExecutionReport`. Now the first gate denial of a KEY (the
//! mount, the order's venue, symbol and side) in a process writes that triple, and each later submit of the key the
//! gate refuses for the same refusal (its typed `RiskVerdict::denial`, never an id's text) is COUNTED: one
//! `vike_journal::JournalRecord::DeniedRepeat` stands for all of them, written when the count's window ends
//! ([`DENIAL_WINDOW_MS`], at the next counted denial), at
//! the key's next order the gate admits or refuses for another reason, before every `Snapshot` (`write_snap`, so at
//! the stop too), and when the core reserves a new range of ids (below). A crash loses at most one window's count.
//!
//! **What the live core does with the order is unchanged.** It is lowered as before: minted, gated, its `OrderDenied`
//! published, heard by its strategy, listed for the alert (`note_denied`), counted by every counter. Only its journal
//! records are held (`vike_journal::Journal::defer_submits`, from its journal write to the gate's verdict in
//! `lower_submit`): dropped for a counted denial, framed for anything else, and always before the order can leave
//! the process (`submit_strategy_order`, and before `arm_emulated`). A core with no journal and a replay core count
//! nothing.
//!
//! **A counted denial's order client id is never minted again, a crash included.** It cannot keep the id the lowering
//! minted from the session's sequence: no record would say the sequence moved, so a restart could mint the id again
//! and a replay would mint every later order's id one off. So the core gives that id back
//! (`OrderClientIdGenerator::give_back`) and mints the denial's id from a RANGE of [`DENIAL_RANGE`] sequence numbers
//! it reserved for counted denials (on the one generator, set aside at the range's next number:
//! `OrderClientIdGenerator::set_aside`): the range starts at the id given back, the `DeniedRepeat` naming it is appended
//! BEFORE the range's first id is handed out, and the generator jumps past it at once and never mints inside it
//! (`OrderClientIdGenerator::reserve`). A boot restore floors the session's sequence at the end of every range the
//! journal names (`crates/vike-core/src/replay/boot/from_snapshot.rs`'s `restore_from`), and a replay core skips each range when its
//! sequence reaches it, where the live core jumped (`CoreConfig::order_client_id_reserved`), so it mints every later
//! order's id byte for byte. A crash spends what is left of a range and never reuses an id: the reservation is a record
//! like a `MintedSubmit`, within the write thread's lag of the page cache (decision 0279).
//!
//! **Their WARN is LOGGED once and then counted, too** (fix B of 2026-11-25: the production tradehub's log of
//! 2026-11-24 was 355.7 MB, 99.9% of it the one line `order denied by RiskGate`, 1,402,540 denials in a day at up to
//! 99 a second). A strategy's denial is said HERE, at the verdict, and not by the engine: [`DenialLog`] keys it by
//! the mount, the verb (a submit, or a modify through [`CoreThread::judged_modify`]) and the gate's TYPED denial
//! (`RiskVerdict::denial`, never the reason's words: decision 0301). A key's first denial is logged in full as every
//! denial was (`vike_execution::execution_engine::warn_order_denied` / `warn_modify_denied`: target
//! `vike_execution::risk`, its `order_client_id` and `reason`); each later one inside [`DENIAL_WINDOW_MS`] is only
//! counted, and the window ends in ONE summary line of the same target (`mount`, `refusal_id`, `count`, `first_ms`,
//! `last_ms`, `last_order_client_id`, `last_error`), said when the window has ended ([`CoreThread::flush_denial_logs`])
//! by the risk clock (`sweep_risk_clock`, a live tradehub core's), before every journal `Snapshot` (`write_snap`, so
//! a paper or multi core with no risk clock says it too), or at the key's next denial past the window; and every
//! count not said yet, whatever its window, at the core's stop ([`CoreThread::say_denial_logs`], the run loop's
//! teardown). So the last count of a flood that stops is not lost. A key that counted nothing in a whole window is
//! forgotten, and its next denial is logged in full again. Its own table, not [`DenialStreak`]: that key is the
//! order's venue, symbol and side, and it counts only what the journal can drop. Every `OrderDenied` /
//! `OrderModifyRejected` is still published per order, and the door's and every other caller's denials are still said
//! per order by the engine. A modify's denial is the gate's or the spot cash rules' ahead of it
//! (`vike_execution::execution_engine::ModifyDenialSlot`), as a submit's is. The same cores as the journal's count: a
//! strategy intent journaled on a live core; a core with no journal and a replay core log every one. The DRAIN's
//! refusals, which never reach a gate, take the same log on every core under the refusal id the strategy hears (the
//! drain's one lane, `cold/broker_drain.rs`'s `deny_legs_as`: the trading status of decision 0305, the
//! mount's leverage cap, an undeclared symbol and the rest; and a modify the mount's budget latch refuses). The
//! judge is part of the key and of the words ([`DenialStage`]): one summary never mixes the gate's denials with the
//! drain's refusals, and neither names the other's judge.
//!
//! Order cadence (a strategy's submit), never the per-message fold: a core whose strategies were never denied pays
//! one `is_empty` per journaled strategy submit, an admitted order nothing for the log, the risk clock and a
//! `Snapshot` one `is_empty` of an empty table.
//!
//! **A strategy's REPEATED gate denial is counted, not journaled one by one** (journal format 35; its suite is
//! `runtime/tests/safety/denial_streaks.rs`). ⚠ A new SEND inside `lower_submit` before the gate frames the held records first
//! (`frame_held_submits`, as `arm_emulated` does), or the order leaves with no write-ahead record. ⚠ A counted denial's id
//! comes from a RESERVED range (`OrderClientIdGenerator::reserve`) that a boot restore floors and a replay core skips, so a
//! new way to SET the session's sequence must keep the ranges.
//! ⚠ **Its WARN (`order denied by RiskGate`, `modify denied by RiskGate`) is said there too, not by the engine**: once per
//! key, then counted in one summary line a `DENIAL_WINDOW_MS` window (the module doc says when it is flushed). Every DRAIN
//! refusal, which no gate reaches, says itself there too under its own judge (`DenialStage::Drain`); a new drain lane goes
//! through `crates/vike-core/src/runtime/cold/broker_drain.rs`'s `deny_legs_as` or `crates/vike-core/src/runtime/cold/denial_streaks.rs`'s `log_strategy_denial`, never
//! a `tracing` call of its own. So
//! a log or `trade health`'s per-target WARN count is NOT the denial count: the summary's `count` field is, and the
//! typed `OrderDenied` events (`denied_orders`, the alert) still come one per order. A new strategy path that gates
//! an order calls `Engine::submit_judged` (which says nothing) only after saying the denial.

use super::*;
use vike_journal::JournalDeniedRepeat;
use vike_model::RefusalOrderDenial;

/// How long a key's denials are counted before the count is journaled (one record a minute while a strategy keeps
/// re-sending a refused order).
pub(crate) const DENIAL_WINDOW_MS: i64 = 60_000;

/// How many order client ids one range reserved for counted denials holds (a v2 session has `2^39` before it rolls).
pub(crate) const DENIAL_RANGE: u64 = 1 << 16;

/// One KEY's counted denials: its mount, the key and the count not journaled yet ([`JournalDeniedRepeat`]), and when
/// its last record was written. The key is read TYPED (`venue`, `symbol`, the record's `side`) and the refusal it
/// counts is the gate's typed denial, never its id's or the record's text: the record carries the count's `error`
/// and no words.
pub(crate) struct DenialStreak {
    pub(in crate::runtime) mount_index: usize,
    pub(in crate::runtime) venue: vike_model::Venue,
    pub(in crate::runtime) symbol: vike_marketdata::Symbol,
    pub(in crate::runtime) denial: Option<RefusalOrderDenial>,
    pub(in crate::runtime) repeat: JournalDeniedRepeat,
    /// The last counted denial's error, its words kept by value ([`keep_denial_error`]): the record is written up to a
    /// window, or a `Snapshot`, after it, and a refusal storm makes more texts than the bounded table holds
    /// (`vike_errors::TEXT_SLOTS`) in that time. [`CoreThread::write_streak`] puts it into the record's `error` as it
    /// writes it, interned again then.
    pub(in crate::runtime) error: Option<vike_errors::KeptError>,
    pub(in crate::runtime) written_ms: i64,
}

/// A strategy submit being lowered whose denial may be counted: its mount, and whether the journal holds its records
/// (a key the gate denied before).
#[derive(Clone, Copy)]
pub(crate) struct DenialCandidate {
    pub(crate) mount_index: usize,
    pub(in crate::runtime) held: bool,
}

/// **Which judge refused a strategy's verb**: the engine's pre-trade gate (`RiskGate`), or the core's drain before
/// the mint. Part of a [`DenialLog`]'s key and of its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DenialStage {
    Gate,
    Drain,
}

/// One KEY's logged denials (the module doc): its mount, verb (`modify`: a modify, else a submit), judge and typed
/// denial, when its window opened, and what it counted since, not said yet: the last one's error, a `Copy`, no words.
pub(crate) struct DenialLog {
    pub(in crate::runtime) mount_index: usize,
    pub(in crate::runtime) modify: bool,
    pub(in crate::runtime) stage: DenialStage,
    pub(in crate::runtime) denial: Option<RefusalOrderDenial>,
    pub(in crate::runtime) opened_ms: i64,
    pub(in crate::runtime) count: u64,
    pub(in crate::runtime) first_ms: i64,
    pub(in crate::runtime) last_ms: i64,
    pub(in crate::runtime) last_order_client_id: OrderClientId,
    pub(in crate::runtime) last_error: Option<vike_errors::ErrorCode>,
}

/// **The core lowering ONE strategy intent, its denial markers cleared when this is dropped**, a panic's unwind
/// included (`apply_strategy_intent_with_cancel_intent`): the [`CoreCold::denial_candidate`] and the
/// [`CoreCold::denial_modify_mount`] that [`CoreThread::begin_denial_candidate`] sets, and the drain's typed names of
/// the submit it lowers ([`CoreHot::submit_names`]). Left set past a panic, the door's next submit or modify would be
/// taken for the strategy's, and read by the strategy order's names.
pub(crate) struct DenialMarks<'a, C: ExecutionClient>(pub(crate) &'a mut CoreThread<C>);
