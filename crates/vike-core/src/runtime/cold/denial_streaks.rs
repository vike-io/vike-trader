//! COLD: the counting of a strategy's repeated denials, reached only on a journaling core (behind `RARE_JOURNAL`),
//! for a refusal, for a modify, at a `Snapshot` or at the stop. Every core, a backtest's too, reaches the log of a
//! drain refusal (`log_strategy_denial`) and `judged_modify`'s one test of the rare word per modify.
//! The contract (journal format 35, the reserved id ranges, the counted WARN) and the types:
//! `crates/vike-core/src/runtime/journaling/denial_streaks.rs`; the drop of a lowering's markers, which every
//! strategy order runs: `crates/vike-core/src/runtime/hot/journaling.rs`.

use crate::runtime::journaling::denial_streaks::{
    DENIAL_RANGE, DENIAL_WINDOW_MS, DenialCandidate, DenialLog, DenialStage, DenialStreak,
};
use vike_execution::execution_engine::{ModifyDenialSlot, warn_modify_denied, warn_order_denied};
use vike_journal::JournalDeniedRepeat;
use vike_model::RefusalOrderDenial;

use super::*;

/// [`DenialStreak::error`] written over with `code`'s words, in its own allocation (`vike_errors::KeptError::assign`):
/// a counted denial of figures alone allocates nothing for it after the first. Out of line: per counted denial, never
/// the fold.
///
/// How often: once per counted denial (`CoreThread::count_denial`): a repeated gate denial of a strategy order on a
/// journaling core; never on a history core (it writes no journal).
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

impl DenialStage {
    /// The words a line names its judge by.
    ///
    /// How often: once per denial line written (a drain refusal's in full, a window's summary); never for an order
    /// admitted.
    const fn judged(self) -> &'static str {
        match self {
            Self::Gate => "denied by RiskGate",
            Self::Drain => "refused at the drain, before the mint",
        }
    }
}

/// A DRAIN refusal's full line ([`DenialStage::Drain`]), the twin of the gate's `warn_order_denied` /
/// `warn_modify_denied`, with the refusal's catalog id and its error; `words` put into words only as the line is written.
///
/// How often: once per drain refusal logged in full (a key's first, and the first after a window that counted
/// nothing), in a backtest and live; never for an order admitted.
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

impl DenialLog {
    /// The window's ONE summary line, of the mount `mount_id`; nothing when it counted nothing.
    ///
    /// How often: once per key per ended window that counted a denial, and once per key at the core's stop.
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
    /// How often: once per strategy modify lowered on a journaling core (`CoreThread::judged_modify`); never on a
    /// history core (it writes no journal).
    fn arm(engine: &'a mut Engine<C>) -> Self {
        engine.modify_denial_for_caller = ModifyDenialSlot::Armed;
        Self(engine)
    }
}

impl<C: ExecutionClient> Drop for ModifyDenialArmed<'_, C> {
    /// How often: once per strategy modify lowered on a journaling core (`CoreThread::judged_modify`), where its
    /// guard ends; never on a history core (it writes no journal).
    fn drop(&mut self) {
        self.0.modify_denial_for_caller = ModifyDenialSlot::Unarmed;
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// At the journal write of mount `mount_index`'s `intent`: a submit is a candidate, and one of a key the gate
    /// denied before has its records held; a modify names its mount for the log ([`Self::judged_modify`]). Every
    /// other intent, and a replay core, nothing.
    ///
    /// How often: once per strategy intent a journaling core journals, before its lowering; never on a history core
    /// (it writes no journal).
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
    ///
    /// How often: once per strategy intent lowered on a journaling core (`DenialMarks`' drop); never on a history
    /// core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn clear_denial_marks(&mut self) {
        self.cold.denial_candidate = None;
        self.cold.denial_modify_mount = None;
    }

    /// The lowering's denial candidacy, taken (`lower_submit`, which tested [`RARE_JOURNAL`] first).
    ///
    /// How often: once per submit lowered on a journaling core (`lower_submit`, behind `RARE_JOURNAL`); never on a
    /// history core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn take_denial_candidate(&mut self) -> Option<DenialCandidate> {
        self.cold.denial_candidate.take()
    }

    /// Whether the lowering's denial was counted ([`Self::count_denial`]), the mark taken (`lower_submit`, which
    /// tested [`RARE_JOURNAL`] first).
    ///
    /// How often: at most once per submit lowered on a journaling core (`lower_submit`, behind `RARE_JOURNAL`); never
    /// on a history core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn take_coalesced_denial(&mut self) -> bool {
        self.cold.coalesced_denial.take().is_some()
    }

    /// The counted denial's mark, cleared once its order is answered by return (`lower_submit`, which tested
    /// [`RARE_JOURNAL`] first).
    ///
    /// How often: at most once per submit lowered on a journaling core (`lower_submit`, behind `RARE_JOURNAL`); never
    /// on a history core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn clear_coalesced_denial(&mut self) {
        self.cold.coalesced_denial = None;
    }

    /// Whether `key`'s denial is the one [`Self::count_denial`] counted, so it is not reported one by one
    /// (`cold/execution_report.rs`'s `publish_reported`, which tested [`RARE_JOURNAL`] first).
    ///
    /// How often: once per `OrderDenied` a journaling core publishes with its report (`publish_reported`, behind
    /// `RARE_JOURNAL`); never on a history core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn is_coalesced_denial(&self, key: OrderIdKey) -> bool {
        self.cold.coalesced_denial == Some(key)
    }

    /// Once the intent is lowered: frame whatever is still held (a submit refused before its gate, held for its
    /// release, an OTO child). The markers are cleared by the lowering's [`DenialMarks`].
    ///
    /// How often: once per strategy intent a journaling core journals, after its lowering; never on a history core
    /// (it writes no journal).
    pub(crate) fn end_denial_candidate(&mut self) {
        self.frame_held_submits();
    }

    /// Frame the held records, `false` when the journal cannot: then the node halts at the drain boundary, as it
    /// does when an order's fence cannot pass (decision 0279's addendum), and the caller sends nothing.
    ///
    /// How often: once per strategy intent a journaling core lowers (at its end), and once more per strategy submit
    /// at its gate's verdict or before its emulated arm; never on a history core (it writes no journal).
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
    ///
    /// How often: once per strategy submit that reaches its engine on a journaling core (`lower_submit`'s candidate
    /// arm); never on a history core (it writes no journal).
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

    /// **Say a strategy's denial through its key's log** ([`DenialLog`]): `mount_index`, `modify`
    /// (else a submit), `stage` (the judge) and `denial` are the key, `order_client_id`, `error` and `words` the
    /// denial's (`words` put into words only by a line written in full). A key's first is logged in full; a later one
    /// inside the window is counted; one past it says the count first and opens the next window with itself, or, when
    /// the window counted nothing, is logged in full again.
    ///
    /// How often: once per strategy order or modify refused: by the gate on a journaling core, by the drain on every
    /// core (a backtest's too); never for an order admitted.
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
    ///
    /// How often: once per journal `Snapshot` (`write_snap`) and once per risk-clock sweep; never per bar, order or
    /// fill.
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
    ///
    /// How often: once per core, at the run loop's teardown.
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
    ///
    /// How often: once per modify lowered (a native modify or a cancel-then-new plan), in a backtest and live; never
    /// for an order that is not modified. A core that journals nothing tests the rare word and calls `modify`
    /// straight.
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
    ///
    /// How often: once per gate denial of a strategy submit whose records the journal holds (a key the gate denied
    /// before); never on a history core (it writes no journal).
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
    ///
    /// How often: once per modify lowered on a journaling core (`judged_modify`, behind `RARE_JOURNAL`); never on a
    /// history core (it writes no journal).
    #[cold]
    #[inline(never)]
    fn take_denial_modify_mount(&mut self) -> Option<usize> {
        self.cold.denial_modify_mount.take()
    }

    /// Remember the key of a denial journaled whole (its example), for the gate's refusal `denial`: a key denied before
    /// for another refusal journals its count first. The record carries the count's `error`, no id word and no words
    /// (SPEC_NO_TEXT §5.2: the journal writes neither beside an error).
    ///
    /// How often: once per gate denial of a strategy submit that was not counted, on a journaling core; never on a
    /// history core (it writes no journal).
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
    ///
    /// How often: once per journal `Snapshot` on a core that holds a denial streak (`write_snap`); never on a history
    /// core (it writes no journal).
    pub(crate) fn write_denial_streaks(&mut self, now: i64) {
        for i in 0..self.cold.denial_streaks.len() {
            self.write_streak(i, now);
        }
    }

    /// Journal key `i`'s count, with the range reserved now, unless it counts nothing. A failed append is said at
    /// ERROR and halts the node at the drain boundary, as a journal that cannot write does.
    ///
    /// How often: once per key per ended count window, at the key's next order admitted or refused for another
    /// reason, per range reserved, and per key before a `Snapshot`; never on a history core (it writes no journal).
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
    ///
    /// How often: one to three times per strategy submit a journaling core lowers (its candidacy, its verdict, its
    /// count); never on a history core (it writes no journal).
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
#[path = "../journaling/tests/denial_streak_words.rs"]
mod denial_streak_words_tests;
