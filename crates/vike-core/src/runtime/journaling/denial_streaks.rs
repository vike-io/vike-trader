//! HOT: runs on every strategy order of a usual run (the `DenialMarks` drop); no split without an F0.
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
//! drain's one lane, `strategy_drive/broker_drain.rs`'s `deny_legs_as`: the trading status of decision 0305, the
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
//! through `crates/vike-core/src/runtime/strategy_drive/broker_drain.rs`'s `deny_legs_as` or this module's `CoreThread::log_strategy_denial`, never
//! a `tracing` call of its own. So
//! a log or `trade health`'s per-target WARN count is NOT the denial count: the summary's `count` field is, and the
//! typed `OrderDenied` events (`denied_orders`, the alert) still come one per order. A new strategy path that gates
//! an order calls `Engine::submit_judged` (which says nothing) only after saying the denial.

use super::*;
use vike_execution::execution_engine::{ModifyDenialSlot, warn_modify_denied, warn_order_denied};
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
    mount_index: usize,
    venue: vike_model::Venue,
    symbol: vike_marketdata::Symbol,
    denial: Option<RefusalOrderDenial>,
    repeat: JournalDeniedRepeat,
    /// The last counted denial's error, its words kept by value ([`keep_denial_error`]): the record is written up to a
    /// window, or a `Snapshot`, after it, and a refusal storm makes more texts than the bounded table holds
    /// (`vike_errors::TEXT_SLOTS`) in that time. [`CoreThread::write_streak`] puts it into the record's `error` as it
    /// writes it, interned again then.
    error: Option<vike_errors::KeptError>,
    written_ms: i64,
}

/// [`DenialStreak::error`] written over with `code`'s words, in its own allocation (`vike_errors::KeptError::assign`):
/// a counted denial of figures alone allocates nothing for it after the first. Out of line: per counted denial, never
/// the fold.
#[inline(never)]
fn keep_denial_error(
    kept: &mut Option<vike_errors::KeptError>,
    code: Option<vike_errors::ErrorCode>,
) {
    match (code, kept) {
        (Some(code), Some(kept)) => kept.assign(code),
        (code, kept) => *kept = code.map(vike_errors::KeptError::from),
    }
}

/// A strategy submit being lowered whose denial may be counted: its mount, and whether the journal holds its records
/// (a key the gate denied before).
#[derive(Clone, Copy)]
pub(crate) struct DenialCandidate {
    pub(crate) mount_index: usize,
    held: bool,
}

/// **Which judge refused a strategy's verb**: the engine's pre-trade gate (`RiskGate`), or the core's drain before
/// the mint. Part of a [`DenialLog`]'s key and of its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DenialStage {
    Gate,
    Drain,
}

impl DenialStage {
    /// The words a line names its judge by.
    const fn judged(self) -> &'static str {
        match self {
            Self::Gate => "denied by RiskGate",
            Self::Drain => "refused at the drain, before the mint",
        }
    }
}

/// A DRAIN refusal's full line ([`DenialStage::Drain`]), the twin of the gate's `warn_order_denied` /
/// `warn_modify_denied`, with the refusal's catalog id and its error; `words` put into words only as the line is written.
#[cold]
#[inline(never)]
fn warn_drain_refused(
    modify: bool,
    denial: Option<RefusalOrderDenial>,
    (order_client_id, error, words): (
        &OrderClientId,
        Option<&vike_errors::ErrorCode>,
        &dyn std::fmt::Display,
    ),
) {
    let verb = if modify { "modify" } else { "order" };
    tracing::warn!(
        target: "vike_execution::risk",
        order_client_id = %order_client_id,
        reason = %words,
        error = ?error,
        refusal_id = denial.map_or("", |d| d.id().word()),
        "{verb} {}",
        DenialStage::Drain.judged(),
    );
}

/// One KEY's logged denials (the module doc): its mount, verb (`modify`: a modify, else a submit), judge and typed
/// denial, when its window opened, and what it counted since, not said yet: the last one's error, a `Copy`, no words.
pub(crate) struct DenialLog {
    mount_index: usize,
    modify: bool,
    stage: DenialStage,
    denial: Option<RefusalOrderDenial>,
    opened_ms: i64,
    count: u64,
    first_ms: i64,
    last_ms: i64,
    last_order_client_id: OrderClientId,
    last_error: Option<vike_errors::ErrorCode>,
}

impl DenialLog {
    /// The window's ONE summary line, of the mount `mount_id`; nothing when it counted nothing.
    fn say_count(&self, mount_id: &str) {
        if self.count == 0 {
            return;
        }
        let verb = if self.modify { "modify" } else { "order" };
        tracing::warn!(
            target: "vike_execution::risk",
            mount = %mount_id,
            refusal_id = self.denial.map_or("", |d| d.id().word()),
            count = self.count,
            first_ms = self.first_ms,
            last_ms = self.last_ms,
            last_order_client_id = %self.last_order_client_id,
            last_error = ?self.last_error,
            "{verb} {}: repeats counted, not logged one by one",
            self.stage.judged(),
        );
    }
}

/// **An engine's `modify_denial_for_caller` armed for ONE strategy modify, cleared when this is dropped**, a panic's
/// unwind included ([`CoreThread::judged_modify`]). Left set, the engine would keep every later modify denial on it,
/// the door's too, for a caller that never takes it, and say none.
struct ModifyDenialArmed<'a, C: ExecutionClient>(&'a mut Engine<C>);

impl<'a, C: ExecutionClient> ModifyDenialArmed<'a, C> {
    fn arm(engine: &'a mut Engine<C>) -> Self {
        engine.modify_denial_for_caller = ModifyDenialSlot::Armed;
        Self(engine)
    }
}

impl<C: ExecutionClient> Drop for ModifyDenialArmed<'_, C> {
    fn drop(&mut self) {
        self.0.modify_denial_for_caller = ModifyDenialSlot::Unarmed;
    }
}

/// **The core lowering ONE strategy intent, its denial markers cleared when this is dropped**, a panic's unwind
/// included (`apply_strategy_intent_with_cancel_intent`): the [`CoreCold::denial_candidate`] and the
/// [`CoreCold::denial_modify_mount`] that [`CoreThread::begin_denial_candidate`] sets, and the drain's typed names of
/// the submit it lowers ([`CoreHot::submit_names`]). Left set past a panic, the door's next submit or modify would be
/// taken for the strategy's, and read by the strategy order's names.
pub(crate) struct DenialMarks<'a, C: ExecutionClient>(pub(crate) &'a mut CoreThread<C>);

impl<C: ExecutionClient> std::ops::Deref for DenialMarks<'_, C> {
    type Target = CoreThread<C>;
    fn deref(&self) -> &CoreThread<C> {
        self.0
    }
}

impl<C: ExecutionClient> std::ops::DerefMut for DenialMarks<'_, C> {
    fn deref_mut(&mut self) -> &mut CoreThread<C> {
        self.0
    }
}

impl<C: ExecutionClient> Drop for DenialMarks<'_, C> {
    fn drop(&mut self) {
        // only a journaled intent sets the markers (`begin_denial_candidate`): one test of the word on any other core
        if self.0.rare & RARE_JOURNAL != 0 {
            self.0.clear_denial_marks();
        }
        self.0.hot.submit_names = None;
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// At the journal write of mount `mount_index`'s `intent`: a submit is a candidate, and one of a key the gate
    /// denied before has its records held; a modify names its mount for the log ([`Self::judged_modify`]). Every
    /// other intent, and a replay core, nothing.
    pub(crate) fn begin_denial_candidate(&mut self, mount_index: usize, intent: &OrderIntent) {
        // the markers' readers test the word first (`DenialMarks`, `lower_submit`, `judged_modify`)
        debug_assert!(
            self.rare & RARE_JOURNAL != 0,
            "only a journaled intent is a denial candidate"
        );
        #[cfg(test)]
        if self.cold.journal_every_denial {
            return;
        }
        if self.hot.config.replay_core {
            return;
        }
        let OrderIntent::Submit(req) = intent else {
            if matches!(intent, OrderIntent::Modify { .. }) {
                self.cold.denial_modify_mount = Some(mount_index);
            }
            return;
        };
        let held = self.streak_index(mount_index, req).is_some();
        if held && let Some(journal) = self.cold.journal.get_mut() {
            journal.defer_submits();
        }
        self.cold.denial_candidate = Some(DenialCandidate { mount_index, held });
    }

    /// [`DenialMarks`]' clear of the two markers, on a journaling core (the only one that sets them).
    #[cold]
    #[inline(never)]
    fn clear_denial_marks(&mut self) {
        self.cold.denial_candidate = None;
        self.cold.denial_modify_mount = None;
    }

    /// The lowering's denial candidacy, taken (`lower_submit`, which tested [`RARE_JOURNAL`] first).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn take_denial_candidate(&mut self) -> Option<DenialCandidate> {
        self.cold.denial_candidate.take()
    }

    /// Whether the lowering's denial was counted ([`Self::count_denial`]), the mark taken (`lower_submit`, which
    /// tested [`RARE_JOURNAL`] first).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn take_coalesced_denial(&mut self) -> bool {
        self.cold.coalesced_denial.take().is_some()
    }

    /// The counted denial's mark, cleared once its order is answered by return (`lower_submit`, which tested
    /// [`RARE_JOURNAL`] first).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn clear_coalesced_denial(&mut self) {
        self.cold.coalesced_denial = None;
    }

    /// Whether `key`'s denial is the one [`Self::count_denial`] counted, so it is not reported one by one
    /// (`execution_report.rs`'s `publish_reported`, which tested [`RARE_JOURNAL`] first).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn is_coalesced_denial(&self, key: OrderIdKey) -> bool {
        self.cold.coalesced_denial == Some(key)
    }

    /// Once the intent is lowered: frame whatever is still held (a submit refused before its gate, held for its
    /// release, an OTO child). The markers are cleared by the lowering's [`DenialMarks`].
    pub(crate) fn end_denial_candidate(&mut self) {
        self.frame_held_submits();
    }

    /// Frame the held records, `false` when the journal cannot: then the node halts at the drain boundary, as it
    /// does when an order's fence cannot pass (decision 0279's addendum), and the caller sends nothing.
    #[inline(never)]
    pub(in crate::runtime) fn frame_held_submits(&mut self) -> bool {
        let Some(journal) = self.cold.journal.get_mut() else { return true };
        let held = journal.deferred_submits().unwrap_or(0) as u64;
        match journal.end_deferred_submits() {
            Ok(()) => {
                self.cold.journaled_since_snap += held;
                true
            }
            Err(e) => {
                tracing::error!(target: "vike_core::core", error = %e,
                    "the journal cannot frame a strategy order's write-ahead records: the order is not sent");
                self.cold.journal_write_failed = true;
                self.hot.journal_refused.store(true, Ordering::Relaxed);
                false
            }
        }
    }

    /// [`Engine::submit_order`] for a strategy's submit, `candidate` its denial's candidacy and `minted` the sequence
    /// its id was minted under (`None`: an id the lowering did not mint). The gate's verdict first: admitted, the
    /// held records are framed and the key's count journaled before the order can leave; refused as the key was
    /// before, the denial is counted ([`Self::count_denial`]); refused otherwise, its records are framed (the key's
    /// example) and the key remembered. A refusal's WARN is said here ([`Self::log_strategy_denial`]), not by the
    /// engine. `names`: the drain's typed `(venue, symbol)` of the order (`CoreHot::submit_names`), which the gate
    /// reads its position by and its registry handle takes, else the mount's own series' (`mount_order_names`).
    pub(in crate::runtime) fn submit_strategy_order(
        &mut self,
        (engine_index, route): (usize, EngineRoute),
        req: &mut OrderRequest,
        (candidate, minted): (DenialCandidate, Option<u64>),
        (slot, names): (Option<OrderCoreId>, Option<(vike_model::Venue, vike_marketdata::Symbol)>),
        now: i64,
        outbox: &mut EventBusOutbox,
    ) {
        let key = names.map(|(_, symbol)| symbol);
        let hint_slot = self.risk_hint_slot(route);
        let verdict = self.engine_mut(engine_index).gate_verdict(req, key, hint_slot, now);
        let mut recorded = true;
        if verdict.ok {
            recorded = self.frame_held_submits();
            if let Some(i) = self.streak_index(candidate.mount_index, req) {
                self.write_streak(i, now);
            }
        } else {
            // the refusal's error, built from its figures (`RefusalExecutionRisk::code`): no words
            let error = verdict.refusal.as_ref().map(vike_risk::RefusalExecutionRisk::code);
            let counted = candidate.held
                && self.count_denial(
                    (engine_index, route),
                    req,
                    (candidate.mount_index, minted),
                    (verdict.denial(), error),
                    now,
                );
            if !counted {
                self.frame_held_submits();
                self.remember_denial(candidate.mount_index, req, verdict.denial(), now);
            }
            // under the id the denial is published with (a counted one's comes from the range)
            self.log_strategy_denial(
                (candidate.mount_index, false, DenialStage::Gate),
                verdict.denial(),
                (&self.name_of_key(req.order_client_id), error.as_ref(), &verdict),
                now,
            );
        }
        let names = names.or_else(|| self.mount_order_names(route));
        // the order's number rides the registration (a counted denial renamed its facts, not its number)
        self.engine_mut(engine_index)
            .submit_judged_as(req, verdict, recorded, slot, names, now, outbox);
    }

    /// **Say a strategy's denial through its key's log** (the module doc's [`DenialLog`]): `mount_index`, `modify`
    /// (else a submit), `stage` (the judge) and `denial` are the key, `order_client_id`, `error` and `words` the
    /// denial's (`words` put into words only by a line written in full). A key's first is logged in full; a later one
    /// inside the window is counted; one past it says the count first and opens the next window with itself, or, when
    /// the window counted nothing, is logged in full again.
    pub(crate) fn log_strategy_denial(
        &mut self,
        (mount_index, modify, stage): (usize, bool, DenialStage),
        denial: Option<RefusalOrderDenial>,
        (order_client_id, error, words): (
            &OrderClientId,
            Option<&vike_errors::ErrorCode>,
            &dyn std::fmt::Display,
        ),
        now: i64,
    ) {
        let say = |order_client_id: &OrderClientId| match stage {
            DenialStage::Gate if modify => warn_modify_denied(order_client_id, words),
            DenialStage::Gate => warn_order_denied(order_client_id, words),
            DenialStage::Drain => {
                warn_drain_refused(modify, denial, (order_client_id, error, words))
            }
        };
        let at = self.cold.denial_logs.iter().position(|l| {
            l.mount_index == mount_index
                && l.modify == modify
                && l.stage == stage
                && l.denial == denial
        });
        let Some(i) = at else {
            say(order_client_id);
            self.cold.denial_logs.push(DenialLog {
                mount_index,
                modify,
                stage,
                denial,
                opened_ms: now,
                count: 0,
                first_ms: 0,
                last_ms: 0,
                last_order_client_id: OrderClientId::default(),
                last_error: None,
            });
            return;
        };
        let log = &mut self.cold.denial_logs[i];
        if now - log.opened_ms >= DENIAL_WINDOW_MS {
            log.opened_ms = now;
            if log.count == 0 {
                say(order_client_id);
                return;
            }
            log.say_count(self.hot.mount_ids.text(mount_index));
            log.count = 0;
        }
        if log.count == 0 {
            log.first_ms = now;
        }
        log.count += 1;
        log.last_ms = now;
        log.last_order_client_id = order_client_id.clone();
        log.last_error = error.copied();
    }

    /// **The flush of the logged denials** (the risk clock's `sweep_risk_clock`, and `write_snap` before every journal
    /// `Snapshot`): every key whose window ended says its count and opens the next one, and a key that counted
    /// nothing in a whole window is forgotten. So the last count of a flood that stops is said within a window and a
    /// clock interval where the risk clock runs, and at the next `Snapshot` or the stop ([`Self::say_denial_logs`])
    /// where it does not.
    pub(crate) fn flush_denial_logs(&mut self, now: i64) {
        if self.cold.denial_logs.is_empty() {
            return;
        }
        let mount_ids = &self.hot.mount_ids;
        self.cold.denial_logs.retain_mut(|log| {
            if now - log.opened_ms < DENIAL_WINDOW_MS {
                return true;
            }
            if log.count == 0 {
                return false;
            }
            log.say_count(mount_ids.text(log.mount_index));
            log.count = 0;
            log.opened_ms = now;
            true
        });
    }

    /// **At the core's stop** (the run loop's teardown): say every count not said yet, whatever its window, and
    /// forget every key.
    pub(crate) fn say_denial_logs(&mut self) {
        let mount_ids = &self.hot.mount_ids;
        for log in self.cold.denial_logs.drain(..) {
            log.say_count(mount_ids.text(log.mount_index));
        }
    }

    /// Run `modify`, a native modify or a cancel-then-new plan of `order_client_id` on engine `engine_index`. While a
    /// strategy's `Modify` is lowered ([`CoreCold::denial_modify_mount`], taken here) its pre-trade denial (the
    /// gate's, or a spot cash rule's) is said through that mount's log ([`Self::log_strategy_denial`]); every other
    /// modify, the engine says it per order. The engine's slot is held by a [`ModifyDenialArmed`], so a panic inside
    /// `modify` cannot leave it armed.
    pub(crate) fn judged_modify<R>(
        &mut self,
        engine_index: usize,
        order_client_id: OrderIdKey,
        now: i64,
        modify: impl FnOnce(&mut Engine<C>) -> R,
    ) -> R {
        // only a journaled intent sets the marker (`begin_denial_candidate`): one test of the word on any other core
        let marked =
            if self.rare & RARE_JOURNAL != 0 { self.take_denial_modify_mount() } else { None };
        let Some(mount_index) = marked else {
            return modify(self.engine_mut(engine_index));
        };
        let (out, denied) = {
            let armed = ModifyDenialArmed::arm(self.engine_mut(engine_index));
            let out = modify(&mut *armed.0);
            (out, std::mem::take(&mut armed.0.modify_denial_for_caller))
        };
        if let ModifyDenialSlot::Denied(denial, refusal) = denied {
            // the id rendered only for the denial's line
            let order_client_id = self.name_of_key(order_client_id);
            self.log_strategy_denial(
                (mount_index, true, DenialStage::Gate),
                denial,
                (&order_client_id, Some(&refusal.code()), &refusal),
                now,
            );
        }
        out
    }

    /// **Count this denial instead of journaling it**, when the key's last denial was for the same refusal, its two
    /// records are held and nothing else was journaled since, and its id was the last one minted: give the id back,
    /// drop the records, take the denial's id from the reserved range (reserving one, journaled, when none is left)
    /// and count it. `false`, with nothing changed, otherwise. `denial` is the gate's typed refusal's lane, `error` the
    /// refusal as it travels (no words: the record writes none beside it, SPEC_NO_TEXT §3).
    fn count_denial(
        &mut self,
        (engine_index, route): (usize, EngineRoute),
        req: &mut OrderRequest,
        (mount_index, minted): (usize, Option<u64>),
        (denial, error): (Option<RefusalOrderDenial>, Option<vike_errors::ErrorCode>),
        now: i64,
    ) -> bool {
        let Some(minted) = minted else { return false };
        let Some(i) = self.streak_index(mount_index, req) else { return false };
        // a ring line already names the id this would give back (`stamp_data_delay`)
        let noted = req.data_delay.is_some_and(|d| !d.is_real_time());
        if self.cold.denial_streaks[i].denial != denial
            || noted
            || self.cold.journal.as_ref().and_then(vike_journal::Journal::deferred_submits)
                != Some(2)
            || !self.hot.order_client_id_gen.give_back(minted)
        {
            return false;
        }
        if let Some(journal) = self.cold.journal.get_mut() {
            journal.drop_deferred_submits();
        }
        let streak = &mut self.cold.denial_streaks[i];
        let repeat = &mut streak.repeat;
        if repeat.count == 0 {
            repeat.first_ms = now;
        }
        repeat.count += 1;
        repeat.last_ms = now;
        // its `error`, built from its figures (`RefusalExecutionRisk::code`) and kept by value until the record is
        // written ([`DenialStreak::error`])
        keep_denial_error(&mut streak.error, error);
        match self.cold.denial_range {
            Some((from, next, end)) if next < end => {
                // the range's next id, under the labels the lowering minted with, on the same generator set aside at
                // `next` (no session copy, no decode); the session's sequence and reserved ranges stay
                let kept = self.hot.order_client_id_gen.set_aside(next);
                // its free keeps it in the list, with no stamp
                let (_, key) = self.mint_order_client_id(route, engine_index, req, None, false);
                self.hot.order_client_id_gen.restore(kept);
                self.cold.denial_range = Some((from, next + 1, end));
                // the same order under its re-minted id: its number and facts follow the key, which names it from now on
                if let Some(order) = self.hot.orders.id_on_key(engine_index, req.order_client_id) {
                    self.hot.orders.rename(order, key);
                }
                req.order_client_id = key;
                if now - self.cold.denial_streaks[i].written_ms >= DENIAL_WINDOW_MS {
                    self.write_streak(i, now);
                }
            }
            _ => {
                // A new range from the id just given back, which is its first (the denial keeps it): journaled now,
                // before the id is handed out, and the session's sequence past it.
                let end = minted + DENIAL_RANGE;
                self.hot.order_client_id_gen.reserve(minted, end);
                self.cold.denial_range = Some((minted, minted + 1, end));
                self.write_streak(i, now);
            }
        }
        self.cold.coalesced_denial = Some(req.order_client_id);
        true
    }

    /// [`Self::judged_modify`]'s marker of a strategy's `Modify`, taken (the caller tested [`RARE_JOURNAL`]).
    #[cold]
    #[inline(never)]
    fn take_denial_modify_mount(&mut self) -> Option<usize> {
        self.cold.denial_modify_mount.take()
    }

    /// Remember the key of a denial journaled whole (its example), for the gate's refusal `denial`: a key denied before
    /// for another refusal journals its count first. The record carries the count's `error`, no id word and no words
    /// (SPEC_NO_TEXT §5.2: the journal writes neither beside an error).
    fn remember_denial(
        &mut self,
        mount_index: usize,
        req: &OrderRequest,
        denial: Option<RefusalOrderDenial>,
        now: i64,
    ) {
        if self.rare & RARE_JOURNAL == 0 || self.hot.config.replay_core {
            return;
        }
        match self.streak_index(mount_index, req) {
            Some(i) if self.cold.denial_streaks[i].denial != denial => {
                self.write_streak(i, now);
                self.cold.denial_streaks[i].denial = denial;
            }
            Some(_) => {}
            None => self.cold.denial_streaks.push(DenialStreak {
                mount_index,
                venue: req.venue,
                symbol: req.symbol,
                denial,
                repeat: JournalDeniedRepeat {
                    mount_id: self.hot.mount_ids.get(mount_index).unwrap_or_default(),
                    venue: req.venue,
                    symbol: req.symbol,
                    side: req.side,
                    count: 0,
                    first_ms: 0,
                    last_ms: 0,
                    order_client_id_session: String::new(),
                    reserved_from: 0,
                    reserved_to: 0,
                    error: None,
                },
                error: None,
                written_ms: now,
            }),
        }
    }

    /// Journal every key's count not journaled yet: before a `Snapshot` (`write_snap`).
    pub(crate) fn write_denial_streaks(&mut self, now: i64) {
        for i in 0..self.cold.denial_streaks.len() {
            self.write_streak(i, now);
        }
    }

    /// Journal key `i`'s count, with the range reserved now, unless it counts nothing. A failed append is said at
    /// ERROR and halts the node at the drain boundary, as a journal that cannot write does.
    fn write_streak(&mut self, i: usize, now: i64) {
        let Some((from, _, to)) = self.cold.denial_range else { return };
        if self.cold.denial_streaks[i].repeat.count == 0 {
            return;
        }
        let session = self.hot.order_client_id_gen.state().0;
        let streak = &mut self.cold.denial_streaks[i];
        streak.repeat.order_client_id_session = session;
        (streak.repeat.reserved_from, streak.repeat.reserved_to) = (from, to);
        // the last counted denial's error from its kept words, interned now: its own handles may be gone by now
        streak.repeat.error =
            streak.error.as_ref().map(|kept| vike_errors::NestedError::new(kept.code()));
        if let Some(journal) = self.cold.journal.get_mut() {
            match journal.append_denied_repeat(now, &streak.repeat) {
                Ok(sequence) => {
                    self.cold.journaled_since_snap += 1;
                    // It rides the report run as a report would (`journal_execution_report`): it causes no fold, so the
                    // next report still names the record before it, the order's `MintedSubmit` or its venue event.
                    let (run_first, run_end) = self.cold.report_run;
                    self.cold.report_run = if sequence == run_end {
                        (run_first, sequence + 1)
                    } else {
                        (sequence, sequence + 1)
                    };
                }
                Err(e) => {
                    tracing::error!(target: "vike_core::core", error = %e,
                        "the journal cannot write a count of repeated denials");
                    self.cold.journal_write_failed = true;
                    self.hot.journal_refused.store(true, Ordering::Relaxed);
                }
            }
        }
        streak.repeat.count = 0;
        streak.written_ms = now;
    }

    /// The streak of mount `mount_index`'s key of `req` (its venue, symbol and side), compared typed. One `is_empty`
    /// on a core whose strategies were never denied.
    fn streak_index(&self, mount_index: usize, req: &OrderRequest) -> Option<usize> {
        if self.cold.denial_streaks.is_empty() {
            return None;
        }
        self.cold.denial_streaks.iter().position(|s| {
            s.mount_index == mount_index
                && s.repeat.side == req.side
                && s.venue == req.venue
                && s.symbol == req.symbol
        })
    }
}

#[cfg(test)]
#[path = "tests/denial_streak_words.rs"]
mod denial_streak_words_tests;
