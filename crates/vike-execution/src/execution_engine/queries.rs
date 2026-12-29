//! Engine read-side helpers: symbol admission, sizes, marks, exposure.

use indexmap::IndexMap;
use vike_model::events::PositionSide;
use vike_model::orders::client_id::OrderIdKey;

use super::{Engine, ExecutionClient, OrderFigures, StaleMark};

/// Most symbols [`Engine::admit_symbol`] admits beyond the mounted one (decision 0173). A
/// LATENCY cap, not a policy: [`Engine::accepts_symbol_key`] scans `extra_symbols` for a fill
/// that is not on the mounted symbol, and `CoreSnapshot::build` makes a position row per held symbol
/// on every published event. Raising it needs the the latency box latency A/B with a many-symbol variant.
pub const MAX_EXTRA_SYMBOLS: usize = 16;

/// What [`Engine::admit_symbol`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitOutcome {
    /// A new symbol joined the engine.
    Admitted,
    /// The symbol was already the engine's: its grid and contract value were replaced.
    Refreshed,
    /// The symbol is the mounted one: no grid, no contract value and no extra symbol is written, only
    /// its margin rate and first mark and, when it is quoted in a currency other than the ledger's,
    /// its conversion rate (`Engine::declare_mount_quote_currency`).
    Mounted,
    /// Nothing was written. The reason is a stable word for the note: `empty-symbol`,
    /// `grid-incomplete`, `symbol-cap`, `release-statement` (the statement GIVES a symbol back and is
    /// [`Engine::unadmit_symbol`]'s), or one of the currency words — `account-currency-unset` (the
    /// engine was never told its account currency), `quote-currency-missing`, `quote-currency-changed`,
    /// `no-quote-rate`, `quote-rate-future`, `quote-rate-stale`, `quote-rate-jump`,
    /// `quote-rate-range` (`Account::admit_quoted` says what each means). One exception to "nothing
    /// was written": `quote-rate-jump` remembers the rate it refused (and its stamp), so that the
    /// same rate offered again by a LATER observation is taken as a real move.
    ///
    /// A margin rate that is not in `(0, 1]` is no longer a refusal: the margin part of the
    /// admission is ignored (the symbol keeps the engine-wide rate), as decision 0183 item 11
    /// states, so a bad figure cannot hold back the rate refresh the same admission carries.
    Refused(&'static str),
}

/// What [`Engine::unadmit_symbol`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnadmitOutcome {
    /// The symbol left the engine and its slot is free again.
    Released,
    /// Nothing was written. The reason is a stable word for the note: `empty-symbol`, `mounted-symbol`
    /// (the engine's own symbol is not an admission), `not-admitted`, `declared-symbol` (a leg declared at
    /// assembly, or a combo leg, is configuration and not a slot), `holds-position`, `has-live-order`,
    /// `recently-traded` (see [`UNADMIT_QUIET_MS`]).
    Refused(&'static str),
}

/// How long after an order of the engine's own registering in a symbol was created the engine still refuses
/// to give the symbol back (`recently-traded`): the time a venue's late word about an order that was
/// cancelled or filled in the same instant needs to arrive. A fill for a symbol the engine does not accept is
/// DROPPED (nothing folds it), so a position the venue opened in that window would be one this book never
/// learns of and no reconcile pass reads. Judged on the engine clock the journal stamps, so a replay agrees.
pub const UNADMIT_QUIET_MS: i64 = 60_000;

/// The most [`NothingToReduce`] claims one engine keeps between two sweeps of the core. A claim is a
/// (symbol, side) fact, so a book needs as many as it has refused closes in flight, which is a handful;
/// past the bound the oldest is dropped (the next refused close re-records it).
const MAX_NOTHING_TO_REDUCE: usize = 32;

/// Which command an engine sent that the venue has not answered yet ([`Engine::unanswered_commands`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnansweredCommand {
    /// A cancel: answered by `OrderCanceled` or `OrderCancelRejected`.
    Cancel,
    /// A modify: answered by `OrderModified` or `OrderModifyRejected`.
    Modify,
}

/// A VENUE's own statement that a reduce-only close found NOTHING TO REDUCE (`RejectCause::NothingToReduce`
/// on the `OrderRejected` that ended it): the venue holds no open position in the closing direction for
/// `symbol`, while this engine's book was sure it did. The engine only records it; the core's cold sweep
/// turns it into a held divergence for the operator (`vike_core`'s `hold_nothing_to_reduce`).
#[derive(Debug, Clone, PartialEq)]
pub struct NothingToReduce {
    /// The symbol the refused close was for, typed as the order held it.
    pub symbol: vike_marketdata::Symbol,
    /// The refused order's side (`+1` buy, `-1` sell). The position it meant to reduce has the OPPOSITE
    /// sign (`vike_model::is_reducing_direction`).
    pub side: i32,
    /// The refused order's order client id, for the line an operator reads: its key in the engine's table.
    pub order_client_id: OrderIdKey,
}

/// **A side table by order key, in insertion order** (the engine's refusal reasons, modifies in flight and commands
/// unanswered): what `IndexMap` was for them, a key being hashed by nothing (decision 0317), so a linear search over
/// the few entries one holds. Its removals are `IndexMap`'s: `shift_remove` keeps the order, `swap_remove` moves the
/// last entry into the place.
pub(super) struct KeyedTable<V>(Vec<(OrderIdKey, V)>);

impl<V> Default for KeyedTable<V> {
    fn default() -> Self {
        KeyedTable(Vec::new())
    }
}

impl<V> KeyedTable<V> {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    fn position(&self, key: OrderIdKey) -> Option<usize> {
        self.0.iter().position(|(k, _)| *k == key)
    }

    pub(super) fn get(&self, key: OrderIdKey) -> Option<&V> {
        self.position(key).map(|at| &self.0[at].1)
    }

    pub(super) fn get_mut(&mut self, key: OrderIdKey) -> Option<&mut V> {
        self.position(key).map(|at| &mut self.0[at].1)
    }

    pub(super) fn contains_key(&self, key: OrderIdKey) -> bool {
        self.position(key).is_some()
    }

    /// `IndexMap::insert`: a held key keeps its place and takes `value`, a new one goes last.
    pub(super) fn insert(&mut self, key: OrderIdKey, value: V) {
        match self.position(key) {
            Some(at) => self.0[at].1 = value,
            None => self.0.push((key, value)),
        }
    }

    pub(super) fn shift_remove(&mut self, key: OrderIdKey) {
        if let Some(at) = self.position(key) {
            self.0.remove(at);
        }
    }

    pub(super) fn swap_remove(&mut self, key: OrderIdKey) {
        if let Some(at) = self.position(key) {
            self.0.swap_remove(at);
        }
    }

    /// `IndexMap::shift_remove_index(0)`: the oldest entry goes.
    pub(super) fn shift_remove_first(&mut self) {
        if !self.0.is_empty() {
            self.0.remove(0);
        }
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(OrderIdKey, &V) -> bool) {
        self.0.retain(|(k, v)| keep(*k, v));
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (OrderIdKey, &V)> {
        self.0.iter().map(|(k, v)| (*k, v))
    }
}

/// One order's entry in `EngineCold::filled_at_cancel`: the final filled quantity its venue's cancel answer stated
/// (`None` until one does), whether a cancel-first modify in flight awaits it (never evicted while so), and whether a
/// reconcile pass read it FILLED (`Engine::note_filled_whole`). The pin rides in the one table, not in a list beside
/// it: that list, read by the fold's `note_filled_at_cancel`, rose the folio-core F0 rows +2.4 and +25.6 instructions a
/// bar with none of it run (2026-12-22; the list alone did not). The two flags keep the entry at 24 bytes.
#[derive(Clone, Copy)]
pub(super) struct CancelCount {
    filled: Option<f64>,
    awaited: bool,
    whole: bool,
}

/// Past `MAX_PENDING_MODIFIES`, the oldest entry of `table` no cancel-first modify awaits goes.
fn evict_unawaited(table: &mut KeyedTable<CancelCount>) {
    if table.len() < super::MAX_PENDING_MODIFIES {
        return;
    }
    let oldest = table.iter().find(|(_, count)| !count.awaited).map(|(key, _)| key);
    if let Some(oldest) = oldest {
        table.shift_remove(oldest);
    }
}

impl<C: ExecutionClient> Engine<C> {
    // --- internals ---

    /// Record the venue's "nothing to reduce" for the refused order `order_client_id` ([`NothingToReduce`]). Cold:
    /// one call per typed refusal, from the `OrderRejected` arm of the lifecycle fold.
    ///
    /// Only a REDUCE-ONLY order of this registry can make a claim: a cause stamped on an opening order is
    /// not a statement about a position, so it records nothing. One claim per (symbol, side) is the whole
    /// fact, so a repeat replaces the earlier.
    pub(super) fn note_nothing_to_reduce(&mut self, order_client_id: OrderIdKey) {
        let Some(mo) = self.registry.get(&order_client_id) else { return };
        if !mo.request.reduce_only {
            return;
        }
        let claim =
            NothingToReduce { symbol: mo.request.symbol, side: mo.request.side, order_client_id };
        self.nothing_to_reduce.retain(|c| !(c.symbol == claim.symbol && c.side == claim.side));
        if self.nothing_to_reduce.len() >= MAX_NOTHING_TO_REDUCE {
            self.nothing_to_reduce.remove(0);
        }
        self.nothing_to_reduce.push(claim);
    }

    /// Take (and clear) the venue's "nothing to reduce" claims recorded since the last call. The core's
    /// cold sweep is the only caller; an empty answer allocates nothing.
    pub fn take_nothing_to_reduce(&mut self) -> Vec<NothingToReduce> {
        std::mem::take(&mut self.nothing_to_reduce)
    }

    /// WHY the registry order keyed `order_client_id` was refused: the refusal as it travels (decision 0319) that its
    /// `OrderRejected`, `OrderDenied` or `OrderModifyRejected` carried (`vike_model::events::OrderRejected::error`),
    /// which a screen puts into words. `None` for an order that was not refused, a refusal that carried no error, an
    /// order restored from a snapshot (the table is not part of one), and the oldest refusals once
    /// `MAX_REJECTION_REASONS` newer ones have landed.
    #[inline]
    pub fn rejection(&self, order_client_id: &OrderIdKey) -> Option<&vike_errors::KeptError> {
        if self.rejection_reasons.is_empty() {
            return None;
        }
        self.rejection_reasons.get(*order_client_id)
    }

    /// Remember a refusal of `order_client_id`: its `error`, no words beside it (SPEC_NO_TEXT §5.2, a screen renders the
    /// error). A refusal with no error says nothing a row can show: it only drops the older refusal it replaces. The
    /// `error` is kept with its words ([`keep_error`]): the table holds it for the node's life and every new observer's
    /// snapshot reads it, long after this process's text table may have dropped the code's own texts. Cold: one call
    /// per refused order.
    pub(super) fn note_rejection(
        &mut self,
        order_client_id: OrderIdKey,
        error: Option<&vike_errors::ErrorCode>,
    ) {
        let Some(error) = error else {
            self.forget_rejection(order_client_id);
            return;
        };
        let kept = keep_error(error);
        if self.rejection_reasons.len() >= super::MAX_REJECTION_REASONS
            && !self.rejection_reasons.contains_key(order_client_id)
        {
            self.rejection_reasons.shift_remove_first();
        }
        self.rejection_reasons.insert(order_client_id, kept);
    }

    /// Drop `order_client_id`'s remembered reason: a modify landed, so the refusal that was shown beside the
    /// live order is stale. Cold: one call per `OrderModified`.
    pub(super) fn forget_rejection(&mut self, order_client_id: OrderIdKey) {
        if !self.rejection_reasons.is_empty() {
            self.rejection_reasons.shift_remove(order_client_id);
        }
    }

    /// The FINAL filled quantity the venue's own cancel answer stated for the order keyed `order_client_id`
    /// (`vike_model::events::OrderCanceled::filled_qty`): a fill the venue reports AFTER its cancel is counted here and in
    /// no registry order, which takes no fill once terminal. `None` for an order no stated cancel ended, an order a
    /// restore read back (the table is not part of a snapshot), and the oldest no cancel-first modify awaits once
    /// `MAX_PENDING_MODIFIES` newer ones have landed. Read through [`Self::final_filled`]. Cold, never per message:
    /// one `is_empty` test while no count is kept and no cancel-first modify waits, a scan of the table otherwise.
    #[inline]
    pub fn filled_at_cancel(&self, order_client_id: &OrderIdKey) -> Option<f64> {
        if self.cold.filled_at_cancel.is_empty() {
            return None;
        }
        self.cold.filled_at_cancel.get(*order_client_id).and_then(|count| count.filled)
    }

    /// **What the order keyed `order_client_id` filled in all, once it may have ended**: the larger of `folded`, its
    /// registry order's `filled_qty` as the caller already read it, and the final count its venue's cancel answer
    /// stated ([`Self::filled_at_cancel`]), so a fill the venue reports after its cancel, which a terminal registry
    /// order no longer takes, is counted. The ONE engine-side answer: a cancel-first modify sizes its replacement from
    /// it (`vike_core`'s `left_to_place`) and the contingency race judges a double fill by it (`note_contingency_races`,
    /// once per resolved race, i.e. per bracket exit: no second registry lookup, and one `is_empty` test while no count
    /// is kept and no cancel-first modify waits).
    #[inline]
    pub fn final_filled(&self, order_client_id: &OrderIdKey, folded: f64) -> f64 {
        self.filled_at_cancel(order_client_id).map_or(folded, |stated| folded.max(stated))
    }

    /// Remember the venue's stated final `filled` of `order_client_id` ([`Self::filled_at_cancel`]): into the entry a
    /// cancel-first modify awaits, else as a new entry, past the bound the oldest no modify awaits evicted. A count
    /// already kept is never LOWERED (a fill is never undone, and the cancel's answer and a reconcile pass's cancelled
    /// or expired row may both state one, in either order). Cold: one call per applied cancel that states one, and per
    /// cancelled or expired row a reconcile pass reads of a modify's old order (`vike_core`'s
    /// `note_modify_final_counts`).
    pub fn note_filled_at_cancel(&mut self, order_client_id: OrderIdKey, filled: f64) {
        let table = &mut self.cold.filled_at_cancel;
        if let Some(count) = table.get_mut(order_client_id) {
            count.filled = Some(count.filled.map_or(filled, |kept| kept.max(filled)));
            return;
        }
        evict_unawaited(table);
        let count = CancelCount { filled: Some(filled), awaited: false, whole: false };
        table.insert(order_client_id, count);
    }

    /// **A reconcile pass read `order_client_id` FILLED** (its terminal row, `vike_core`'s `note_modify_final_counts`): a
    /// whole fill, whatever count the row states (fxcm's and okx's algo rows carry 0), so a cancel-first modify of it
    /// moves nothing ([`Self::filled_whole`]). Into the entry a modify awaits, else a new one, as
    /// [`Self::note_filled_at_cancel`]. Cold: per Filled row a pass reads of a modify's old order.
    pub fn note_filled_whole(&mut self, order_client_id: OrderIdKey) {
        let table = &mut self.cold.filled_at_cancel;
        if let Some(count) = table.get_mut(order_client_id) {
            count.whole = true;
            return;
        }
        evict_unawaited(table);
        table.insert(order_client_id, CancelCount { filled: None, awaited: false, whole: true });
    }

    /// Whether a reconcile pass read `order_client_id` FILLED ([`Self::note_filled_whole`]). Cold: a resumed modify's
    /// boundary and its replacement's sizing, one `is_empty` test while no count is kept.
    pub fn filled_whole(&self, order_client_id: &OrderIdKey) -> bool {
        !self.cold.filled_at_cancel.is_empty()
            && self.cold.filled_at_cancel.get(*order_client_id).is_some_and(|count| count.whole)
    }

    /// **A cancel-first modify of `order_client_id` is about to send its cancel**: forget a count an EARLIER order under
    /// the same id left (an operator's id used again once the first order left the registry), so the replacement is
    /// never sized from it, and keep the count this cancel states from eviction until the modify ends
    /// ([`Self::release_filled_at_cancel`]): an awaited entry, no count yet. Cold: once per cancel-first modify.
    pub fn forget_filled_at_cancel(&mut self, order_client_id: OrderIdKey) {
        let table = &mut self.cold.filled_at_cancel;
        table.shift_remove(order_client_id);
        evict_unawaited(table);
        table.insert(order_client_id, CancelCount { filled: None, awaited: true, whole: false });
    }

    /// [`Self::forget_filled_at_cancel`] of a cancel-first modify a `Snapshot` kept (`vike_core`'s `put_back_modifies`),
    /// at the boot and again at the mount's bind or the account's join that puts it in flight: a count already noted
    /// for it (a reconcile pass's cancelled or expired row of its old order, or its FILLED mark,
    /// [`Self::note_filled_whole`], read while it waited) is that order's own and stays, kept from eviction from then
    /// on. Cold: once per kept modify, and per bind or join.
    pub fn await_filled_at_cancel(&mut self, order_client_id: OrderIdKey) {
        match self.cold.filled_at_cancel.get_mut(order_client_id) {
            Some(count) => count.awaited = true,
            None => self.forget_filled_at_cancel(order_client_id),
        }
    }

    /// The modify of `order_client_id` has ended: its stated count may be evicted again, and an entry whose cancel
    /// stated none goes ([`Self::forget_filled_at_cancel`]). Cold: once per ended modify.
    pub fn release_filled_at_cancel(&mut self, order_client_id: OrderIdKey) {
        let table = &mut self.cold.filled_at_cancel;
        let Some(count) = table.get_mut(order_client_id) else { return };
        if count.filled.is_some() {
            count.awaited = false;
        } else {
            table.shift_remove(order_client_id);
        }
    }

    /// **A resumed modify awaits the end of `order_client_id`, an order no registry holds** (`vike_core`'s
    /// `restore_modifies`, and `cancel_unheld` as it sends the cancel): the venue's answer is kept from here
    /// ([`Self::unheld_cancel`]) until [`Self::forget_unheld_cancel`]. Cold: once per resumed modify.
    pub fn await_unheld_cancel(&mut self, order_client_id: OrderIdKey) {
        if !self.cold.unheld_cancels.iter().any(|(k, _)| *k == order_client_id) {
            self.cold.unheld_cancels.push((order_client_id, super::UnheldCancel::default()));
        }
    }

    /// What the venue said so far of `order_client_id`, an order no registry holds whose cancel was sent
    /// ([`Self::await_unheld_cancel`]): nothing, for any other. Cold: per boundary while a resumed modify waits.
    pub fn unheld_cancel(&self, order_client_id: &OrderIdKey) -> super::UnheldCancel {
        let told = self.cold.unheld_cancels.iter().find(|(k, _)| k == order_client_id);
        told.map_or_else(Default::default, |&(_, told)| told)
    }

    /// The modify of `order_client_id` has ended: an answer kept for it is no longer kept. Cold: once per ended modify.
    pub fn forget_unheld_cancel(&mut self, order_client_id: OrderIdKey) {
        self.cold.unheld_cancels.retain(|(k, _)| *k != order_client_id);
    }

    /// The LIMIT price of the modify this engine sent on `order_client_id` that the venue has not answered, if
    /// one is in flight and younger than `PENDING_MODIFY_TTL_MS` on the engine clock: where the
    /// resting price is about to move to (`OrderView::pending_price`). A newer modify replaces an
    /// older one, so with two in flight this is the last one sent. One `is_empty` test while no
    /// modify is in flight, which is nearly always.
    #[inline]
    pub fn pending_modify_price(&self, order_client_id: &OrderIdKey) -> Option<f64> {
        if self.pending_modify_price.is_empty() {
            return None;
        }
        let &(px, sent_ms) = self.pending_modify_price.get(*order_client_id)?;
        (self.now_ms.saturating_sub(sent_ms) <= super::PENDING_MODIFY_TTL_MS).then_some(px)
    }

    /// Whether [`Self::pending_modify_price`]'s table holds any modify, answered by the clock or not: while it holds
    /// none, no order's pending price can move without a registry write.
    #[inline]
    pub fn modifies_pending(&self) -> bool {
        !self.pending_modify_price.is_empty()
    }

    /// The first engine-clock instant after `now_ms` at which [`Self::pending_modify_price`] stops answering for a
    /// modify on the clock alone (its `PENDING_MODIFY_TTL_MS` run out), `None` while none is still answered: a reader
    /// that published the pending prices republishes them then. One pass over the modifies in flight.
    pub fn pending_modify_expires_after(&self, now_ms: i64) -> Option<i64> {
        self.pending_modify_price
            .iter()
            .map(|(_, &(_, sent_ms))| sent_ms.saturating_add(super::PENDING_MODIFY_TTL_MS + 1))
            .filter(|&expires| expires > now_ms)
            .min()
    }

    /// Remember that a modify to limit price `px` was sent on `order_client_id` at `now_ms`. Cold: one call per
    /// modify with a price. It first drops what can no longer be read (older than the TTL, or an order
    /// that ended before the venue answered its modify), which is what puts the table back to empty
    /// once nothing is in flight: the publish pays `pending_modify_price`'s `is_empty` test only
    /// while it is, a search per resting order when a dead entry stays behind.
    pub(super) fn note_pending_modify(
        &mut self,
        order_client_id: OrderIdKey,
        px: f64,
        now_ms: i64,
    ) {
        let registry = &self.registry;
        self.pending_modify_price.retain(|k, &(_, sent_ms)| {
            now_ms.saturating_sub(sent_ms) <= super::PENDING_MODIFY_TTL_MS
                && registry.status_of(&k).is_some_and(|status| !status.is_terminal())
        });
        // Moved to the end, so the entry evicted at the bound is the one sent longest ago.
        self.pending_modify_price.shift_remove(order_client_id);
        if self.pending_modify_price.len() >= super::MAX_PENDING_MODIFIES {
            self.pending_modify_price.shift_remove_first();
        }
        self.pending_modify_price.insert(order_client_id, (px, now_ms));
    }

    /// Drop `order_client_id`'s pending modify: the venue answered it (`OrderModified` or `OrderModifyRejected`).
    /// Cold: one call per modify answer.
    pub(super) fn forget_pending_modify(&mut self, order_client_id: OrderIdKey) {
        if !self.pending_modify_price.is_empty() {
            self.pending_modify_price.shift_remove(order_client_id);
        }
    }

    /// The cancels and modifies this engine sent that the venue has not answered, each with the engine clock
    /// of its first send (`EngineCold::unanswered_cancels`): what the core's watchdog rung for unanswered commands
    /// reads, on its own cold clock.
    pub fn unanswered_commands(
        &self,
    ) -> impl Iterator<Item = (OrderIdKey, UnansweredCommand, i64)> + '_ {
        let cancels = self.cold.unanswered_cancels.iter();
        let modifies = self.cold.unanswered_modifies.iter();
        cancels
            .map(|(c, &at)| (c, UnansweredCommand::Cancel, at))
            .chain(modifies.map(|(c, &at)| (c, UnansweredCommand::Modify, at)))
    }

    /// Remember that `command` was sent on `order_client_id` at `now_ms`. One already unanswered keeps its FIRST
    /// send's clock: a sweep that repeats its cancel (the dead-man's) does not restart the watch.
    pub(super) fn note_unanswered(
        &mut self,
        order_client_id: OrderIdKey,
        command: UnansweredCommand,
        now_ms: i64,
    ) {
        let table = self.unanswered_table(command);
        if table.len() < super::MAX_UNANSWERED_COMMANDS && !table.contains_key(order_client_id) {
            table.insert(order_client_id, now_ms);
        }
    }

    /// [`Self::note_unanswered`] for each cancel of a batch, at the engine clock.
    pub(super) fn note_unanswered_cancels(&mut self, order_client_ids: &[OrderIdKey]) {
        let now_ms = self.now_ms;
        for &order_client_id in order_client_ids {
            self.note_unanswered(order_client_id, UnansweredCommand::Cancel, now_ms);
        }
    }

    /// Forget `order_client_id`'s unanswered `command`: the venue answered it, its order ended, or the
    /// watchdog spoke for it. One `is_empty` test while nothing is unanswered.
    pub fn forget_unanswered(&mut self, order_client_id: &OrderIdKey, command: UnansweredCommand) {
        let table = self.unanswered_table(command);
        if !table.is_empty() {
            table.swap_remove(*order_client_id);
        }
    }

    fn unanswered_table(&mut self, command: UnansweredCommand) -> &mut KeyedTable<i64> {
        match command {
            UnansweredCommand::Cancel => &mut self.cold.unanswered_cancels,
            UnansweredCommand::Modify => &mut self.cold.unanswered_modifies,
        }
    }

    /// Whether a modify of `order_client_id` was sent, or answered, within `MODIFY_SETTLE_MS` of `now_ms`: a
    /// reconcile pass then leaves the order's terms alone (`recon::diff_order_terms`). One `is_empty`
    /// test while nothing was modified lately.
    pub fn modify_settling(&self, order_client_id: &OrderIdKey, now_ms: i64) -> bool {
        !self.cold.modify_marks.is_empty()
            && self
                .cold
                .modify_marks
                .get(*order_client_id)
                .is_some_and(|&at| now_ms.saturating_sub(at) <= super::MODIFY_SETTLE_MS)
    }

    /// Mark `order_client_id`'s modify as sent or answered at `now_ms` ([`Self::modify_settling`]). Cold: one call
    /// per modify send and per modify answer. It first drops the marks past `MODIFY_SETTLE_MS`, so the
    /// table is empty again once nothing was modified for a pass.
    pub(super) fn note_modify(&mut self, order_client_id: OrderIdKey, now_ms: i64) {
        self.cold
            .modify_marks
            .retain(|_, &at| now_ms.saturating_sub(at) <= super::MODIFY_SETTLE_MS);
        // Moved to the end, so the mark evicted at the bound is the oldest.
        self.cold.modify_marks.shift_remove(order_client_id);
        if self.cold.modify_marks.len() >= super::MAX_PENDING_MODIFIES {
            self.cold.modify_marks.shift_remove_first();
        }
        self.cold.modify_marks.insert(order_client_id, now_ms);
    }

    /// True when this engine folds venue events for `symbol` (a bar series', a fill's) — the primary symbol or any
    /// `extra_symbols` entry: the mounted symbol's handle, then one probe of the extra symbols' set
    /// (`extra_handles`), never a scan of them. No text is read.
    #[inline]
    pub fn accepts_symbol_key(&self, symbol: vike_marketdata::Symbol) -> bool {
        symbol == self.symbol || self.accepts_extra_symbol(symbol)
    }

    /// [`Self::accepts_symbol_key`]'s probe of the extra symbols, out of line ([`extra_handles_hold`]): inlined, the
    /// set's probe grew `fold_fill`'s and `early_denial`'s frames for a symbol the mounted one already answers (F0
    /// 2026-12-13, core row: +4 instructions a fill).
    #[inline]
    fn accepts_extra_symbol(&self, symbol: vike_marketdata::Symbol) -> bool {
        extra_handles_hold(&self.extra_handles, symbol)
    }

    /// The key of `symbol` on this engine's venue.
    #[inline]
    pub fn instrument(&self, symbol: vike_marketdata::Symbol) -> vike_model::InstrumentKey {
        vike_model::InstrumentKey { venue: self.venue, symbol }
    }

    /// The other symbols this engine accepts ([`Self::accepts_symbol_key`]), in the order they joined.
    pub fn extra_symbols(&self) -> &[vike_marketdata::Symbol] {
        &self.extra_symbols
    }

    /// Replace [`Self::extra_symbols`] (a builder's or a test's whole list), its set with it.
    pub fn set_extra_symbols(&mut self, symbols: Vec<vike_marketdata::Symbol>) {
        for &symbol in &symbols {
            self.account.note_premium_paid(symbol);
        }
        self.extra_handles = symbols.iter().map(|&symbol| (symbol, ())).collect();
        for &symbol in &symbols {
            self.state_lot(symbol);
        }
        self.extra_symbols = symbols;
    }

    /// Append one symbol to [`Self::extra_symbols`] (an admission, a combo leg, a builder), its set with it. Where a symbol
    /// enters the engine, so its premium fact is typed here (`Account::note_premium_paid`).
    pub fn push_extra_symbol(&mut self, symbol: vike_marketdata::Symbol) {
        self.account.note_premium_paid(symbol);
        self.extra_handles.insert(symbol, ());
        self.extra_symbols.push(symbol);
        self.state_lot(symbol);
    }

    /// [`Self::extra_symbols`] in the form the read model publishes ([`crate::VenueBlock::extra_symbols`]),
    /// shared between publishes while the symbols do not change.
    ///
    /// `vike_core::snapshot::build` calls this once per engine per publish, per event on a sporadic
    /// feed. An engine with no extra symbol (every venue mount) answers with one `is_empty` test and
    /// no allocation, lock or refcount. Otherwise the answer is the list from the last call when it
    /// still equals the field, one comparison of the names, and a rebuilt one when it does not: the
    /// list is rewritten by its setters (a combo lowering, a test, `from_snapshot`), so nothing is
    /// trusted but the comparison. The value is always what `extra_symbols.clone()` was.
    pub fn published_extra_symbols(&self) -> crate::SymbolList {
        if self.extra_symbols.is_empty() {
            return crate::SymbolList::default();
        }
        // One thread reads this; a poisoned lock holds a whole list or none, both valid.
        let mut published =
            self.extra_symbols_published.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if published.as_slice() != self.extra_symbols.as_slice() {
            *published = self.extra_symbols.iter().map(ToString::to_string).collect();
        }
        published.clone()
    }

    /// Take one more symbol into this engine ON DEMAND (decision 0173): the body of
    /// [`crate::Command::AdmitSymbol`], run on the fold thread with no network because the command
    /// carries the facts.
    ///
    /// What it writes, and nothing else: the symbol joins [`Self::extra_symbols`] (so
    /// [`Self::accepts_symbol_key`], funding and liquidation folds and the published
    /// `VenueBlock::trades` see it), its grid joins its row of `RiskLimits::symbol_rows` marked `on_demand`
    /// (so [`vike_model::RiskLimits::grid_for`] stops falling back to the mounted symbol's scalars),
    /// its contract value joins the account's grid when it is not the default, and its margin mode
    /// (`SymbolAdmission::margin_mode`: isolated-only, cash) joins the account's admitted-mode grid when it
    /// is not `Cross` (`Account::admit_margin_mode`, for the next position opened from flat; the mounted
    /// symbol's mode is the mount's and is not read). The price collar
    /// needs no row: `collar_for` falls back to the engine's global rate. Neither does the initial
    /// margin, unless the admission states the symbol's own (`SymbolAdmission::initial_margin_requirement`, which
    /// writes its margin rate, the wire's `initial_margin_by_symbol` row); otherwise `initial_margin_for` falls back to the engine-wide rate. The
    /// admission is the COMPLETE statement of that row for a symbol it admitted: sent again with no
    /// figure (or an ignored one), it REMOVES the row it wrote before.
    ///
    /// **A symbol quoted in a currency other than the account's** (`SymbolAdmission::quote_currency`) is
    /// admitted only once the engine has been told its account currency (`Self::set_account_currency`),
    /// and with a usable, fresh `quote_rate` stamped no further ahead of the engine's clock than
    /// `QUOTE_RATE_FUTURE_SKEW_MS`, and its contract value is installed as the
    /// EFFECTIVE value — the venue's unit times the rate — so every money number on the order path
    /// comes out in the account's currency (`Account::admit_quoted`). The same admission, sent again
    /// with a newer rate, is how the rate is refreshed, for every symbol quoted in that currency.
    ///
    /// Refused with a named reason and NO state change: an empty symbol, a grid without a tick or
    /// without a lot (a `None` field inherits the MOUNTED symbol's scalar, which is the defect), and
    /// a new symbol past [`MAX_EXTRA_SYMBOLS`]. The mounted symbol's scalars ARE its grid: a statement
    /// of its grid ALONE (`SymbolAdmission::states_the_grid_alone`, decision 0337: the venue's grid
    /// moved) writes those four and nothing else, and any other admission of it takes no grid and
    /// only its margin rate, its `initial_mark` (when the engine holds no mark for it) and,
    /// on a ledger that is not in the mount's money, its quote currency and rate (the same words and
    /// rules as any foreign-quoted symbol: a EUR account on `EURUSD` admits the mount quoted in `USD`
    /// and the rate is how it is renewed; see [`Self::declare_mount_quote_currency`]), and, on a `paper`
    /// engine, its contract value, which its client is told too ([`ExecutionClient::on_contract_value`]). A
    /// known symbol is REFRESHED, which is what makes the command safe to re-send. A leg DECLARED at assembly keeps
    /// the row it was declared with, but for a statement of its grid alone, which moves that row and keeps it declared.
    ///
    /// COLD: once per admission, never per message. Replay-safe: every input rides the journaled
    /// command, and every field it writes is in `EngineSnapshot` (`extra_symbols`, `limits`, the
    /// account's contract values), so a `Snapshot` taken after it restores the same engine.
    pub fn admit_symbol(&mut self, a: &crate::SymbolAdmission) -> AdmitOutcome {
        let outcome = self.admission(a);
        // whatever it answers, an admission may have written contract values, the fx book or a seed's cell: the
        // valuation table catches up (`Self::sync_valuation_slots`' list of writers)
        self.sync_valuation_slots();
        // ...and a grid row or the mount's scalars: the client holds the symbol on the lot it leaves
        if !a.symbol.trim().is_empty() {
            let symbol = vike_marketdata::Symbol::new(a.symbol.as_str());
            self.state_lot(symbol);
            // the mount's grid moved: its lot is every extra symbol's that has none of its own (`RiskLimits::grid_for`)
            if symbol == self.symbol && a.states_the_grid_alone() {
                for at in 0..self.extra_symbols.len() {
                    let extra = self.extra_symbols[at];
                    if self.gate.limits.own_lot_size(extra, self.symbol).is_none() {
                        self.state_lot(extra);
                    }
                }
            }
        }
        outcome
    }

    /// [`Self::admit_symbol`]'s body, before the valuation table catches up.
    fn admission(&mut self, a: &crate::SymbolAdmission) -> AdmitOutcome {
        let symbol = a.symbol.as_str();
        // A statement that GIVES a symbol back is `Self::unadmit_symbol`'s: the core's arm routes it there,
        // and a caller that hands one to this door gets a refusal, never a read of its empty grid.
        if a.release {
            return AdmitOutcome::Refused("release-statement");
        }
        if symbol.trim().is_empty() {
            return AdmitOutcome::Refused("empty-symbol");
        }
        // The symbol's own margin rate, judged before anything is written. A rate outside (0, 1] is
        // no leverage anybody holds (0 is infinite leverage, above 1 is a negative one), and
        // decision 0183 item 11 says such a figure is IGNORED, like a bad `initial_mark`: the symbol
        // keeps the engine-wide rate. It does NOT refuse the admission, because the same admission
        // carries the quote-currency rate refresh, and a bad margin figure must not keep a position's
        // conversion rate from being renewed. Ignored means exactly `None` below (so a live engine and
        // a replay agree: a NaN here is journaled as `null`, which reads back as `None`).
        let initial_margin = match a.initial_margin_requirement {
            None => None,
            Some(x) if x.is_finite() && x > 0.0 && x <= 1.0 => Some(x),
            Some(x) => {
                tracing::warn!(
                    target: "vike_execution::oms",
                    symbol,
                    initial_margin_requirement = x,
                    "AdmitSymbol: a margin rate outside (0, 1] is ignored; the symbol is margined at \
                     the engine-wide rate"
                );
                None
            }
        };
        if symbol == self.symbol {
            // THE MOUNT'S GRID MOVED (decision 0337): a statement of its grid ALONE writes the four scalars, which ARE
            // the mounted symbol's grid, and nothing else (its money, mark and unit are other statements' business).
            if a.states_the_grid_alone() {
                let (grid, limits) = (&a.grid, &mut *self.gate.limits);
                (limits.tick_size, limits.lot_size, limits.min_notional, limits.min_qty) =
                    (grid.tick_size, grid.lot_size, grid.min_notional, grid.min_qty);
                // its banded grid with its tick (`vike_model::RiskLimits::tick_bands`; never journaled)
                limits.tick_bands = grid.tick_bands;
                return AdmitOutcome::Mounted;
            }
            // THE MOUNT'S OWN MONEY (decision 0183, the mounted-symbol amendment). The mounted symbol
            // is booked in the account's currency when it is quoted in it (a USD account on EURUSD:
            // no admission is needed and none is read). On a ledger that is NOT in the mount's money
            // (a EUR account on EURUSD) it is a foreign-quoted symbol like any other and its rate
            // rides THIS admission: a currency named here, or a mount already held foreign, is judged
            // by the same rules as an admitted symbol (`rate_mounted_symbol`), and a refusal leaves
            // the engine untouched. An admission that names no currency of a mount that is not held
            // foreign is read as it always was, so an engine with no foreign mount (every USD
            // account) never reaches the judgement.
            if (a.quote_currency.is_some() || self.account.is_foreign_quoted(self.symbol))
                && let Err(why) = self.rate_mounted_symbol(a)
            {
                return AdmitOutcome::Refused(why);
            }
            // Beyond that the mounted symbol takes no grid (but from a statement of its grid alone,
            // above) and no contract value from an admission (a paper engine's is the one exception, below),
            // but it may be margined differently from the engine-wide
            // rate: a spot mount on a perp's leverage says so here, and only this (and the first
            // mark, below) is written. A `None` writes NOTHING here, unlike a re-admitted symbol
            // below: the mounted symbol's row may be the operator's (`Command::SetMargin`, the
            // leverage pill), which no admission owns.
            if let Some(initial_margin) = initial_margin {
                self.gate.limits.symbol_rows.set_initial_margin(self.symbol, initial_margin);
            }
            // A PAPER engine's mount was valued off its NAME at assembly, and a name that fixes no unit (an
            // IG epic, `vike_paper::paper_contract_value`) has only the venue's facts, which the node reads
            // over the venue's demo login (the owner's ruling of 2026-11-16). The engine books by the stated
            // unit and tells its book, so the ledger and the fills agree. A demo or live mount keeps the unit
            // its start read.
            if self.stated_tier() == Some(vike_model::AccountTier::Paper)
                && !self.account.is_foreign_quoted(self.symbol)
                && let Some(value) = a.contract_value.map(vike_model::ContractValue::folded)
            {
                self.account.admit_contract_value(symbol, value);
                self.client.on_contract_value(self.symbol, value);
            }
            // ...and the caller's observed price, when the engine holds NO mark for its own symbol: a
            // labelled engine's mounted symbol (a lane twin's `BTCUSDT.P`) gets no tick from the
            // venue's quote route, so this admission is the only price that can reach it, and the
            // first order is otherwise judged with no mark (a market order at notional zero).
            self.seed_initial_mark(self.symbol, a.initial_mark, a.initial_mark_ms);
            return AdmitOutcome::Mounted;
        }
        if a.grid.tick_size.is_none() || a.grid.lot_size.is_none() {
            return AdmitOutcome::Refused("grid-incomplete");
        }
        // the command's text, interned once for every read and row below
        let key = vike_marketdata::Symbol::new(symbol);
        let known = self.accepts_symbol_key(key);
        if !known && self.extra_symbols.len() >= MAX_EXTRA_SYMBOLS {
            return AdmitOutcome::Refused("symbol-cap");
        }
        // A DECLARED leg's grid moved (decision 0337 items 3 and 6): a statement of its grid ALONE moves the row it was
        // declared with, which stays a declared one (never `on_demand`), and nothing else. Judged BEFORE the currency,
        // which it does not state, as the mount's statement is above: a leg an earlier admission put in another
        // currency would otherwise refuse it `quote-currency-missing`, and its row would never follow the datahub.
        if known
            && a.states_the_grid_alone()
            && self.gate.limits.symbol_rows.grid(key).is_some_and(|g| !g.on_demand)
        {
            let row = vike_model::SymbolGrid { on_demand: false, ..a.grid.clone() };
            self.gate.limits.symbol_rows.set_grid(key, row);
            return AdmitOutcome::Refreshed;
        }
        // THE SYMBOL'S CURRENCY, judged before anything is written (every refusal below leaves the
        // engine untouched, bar the jump memory `Account::admit_quoted` documents). A symbol quoted
        // in the account's own currency (no `quote_currency`, or one equal to `quote_asset`) takes the
        // single-currency path unchanged. One quoted in another currency is admitted only with a
        // usable rate, and its contract value is installed by the account as the EFFECTIVE value
        // (the unit times the rate): see `account/fx.rs`.
        let foreign = match self.quote_currency_of(a) {
            Ok(foreign) => foreign,
            Err(why) => return AdmitOutcome::Refused(why),
        };
        if let Some(currency) = foreign {
            // Every rate is "account-currency units per one unit of `currency`", so a rate against a
            // currency the engine was never TOLD is a number in an unknown unit: `quote_asset` still
            // being the constructor's `"USDT"` would make the commission rule drop an OANDA commission in `USD` as a
            // third currency and `apply_account_state` pick the wrong balance, with no error.
            if !self.account_currency_known() {
                return AdmitOutcome::Refused("account-currency-unset");
            }
            let rate = a.quote_rate.zip(a.rate_as_of_ms);
            if let Err(why) = self.account.admit_quoted(
                key,
                currency,
                a.contract_value,
                rate,
                self.quote_asset,
                self.now_ms,
            ) {
                return AdmitOutcome::Refused(why);
            }
        }
        if !known {
            self.push_extra_symbol(key);
        }
        // Keyed by the RAW symbol, as `declared_symbol_grids` keys a declared leg: `grid_for` looks
        // it up by the string the order carries, interned here once for the three rows below. A leg
        // DECLARED at assembly keeps the row (and the feed-backed pricing) it was declared with:
        // re-admitting it must not mark it `on_demand`, which would deny its market orders (a statement of its grid
        // alone moves the row and keeps it declared, above). A combo leg
        // with no row, and a new symbol, get the admission's (`key`, interned above); only a symbol that was not known is
        // `on_demand`.
        let prior = self.gate.limits.symbol_rows.grid(key).map(|g| g.on_demand);
        // `RiskLimits::initial_margin_for` reads this row ahead of the engine-wide rate everywhere. The admission
        // is the COMPLETE statement of an admitted symbol's margin row (the node re-sends it with
        // every refresh): `Some` writes or replaces the row, and `None` REMOVES the row an earlier
        // admission wrote, so a venue that has dropped its leverage figure cannot leave the old,
        // more permissive one margining the symbol. Removal is for a symbol this admission owns: a
        // RE-admitted one (not the first sight of the name, whose row may be an operator's) that is
        // not a leg declared at assembly (`prior == Some(false)`, which keeps what it was given).
        match initial_margin {
            Some(initial_margin) => {
                self.gate.limits.symbol_rows.set_initial_margin(key, initial_margin);
            }
            None if known && prior != Some(false) => {
                self.gate.limits.symbol_rows.remove_initial_margin(key);
            }
            None => {}
        }
        if prior != Some(false) {
            let on_demand = !known || prior == Some(true);
            let row = vike_model::SymbolGrid { on_demand, ..a.grid.clone() };
            self.gate.limits.symbol_rows.set_grid(key, row);
            // The mode the NEXT position opened from flat on this symbol takes (decision 0218). Like the
            // margin row above it is the admission's complete statement (`None` removes an earlier one),
            // and like the grid row a leg DECLARED at assembly is left to the mount's own grid.
            self.account.admit_margin_mode(symbol, a.margin_mode);
        }
        // A refresh that carries no contract value leaves the one an earlier admission (or the
        // restore) installed: `None` means "the default", which a first admission already is.
        // (A foreign-quoted symbol's value went in with its rate above.)
        if foreign.is_none()
            && let Some(value) = a.contract_value
        {
            self.account.admit_contract_value(symbol, value);
        }
        // The caller's observed price becomes the symbol's first mark when the engine has none: it is the
        // ONLY way a price reaches an engine before the symbol is accepted (quotes for an unaccepted
        // symbol are dropped), and without it the first order is judged with no mark.
        self.seed_initial_mark(key, a.initial_mark, a.initial_mark_ms);
        // a rate taken for a symbol quoted in another currency: the client hears the one that stands
        if foreign.is_some() {
            self.state_quote_rate(key);
        }
        if known { AdmitOutcome::Refreshed } else { AdmitOutcome::Admitted }
    }

    /// **Give an on-demand symbol BACK** (decision 0205): the body of a [`crate::SymbolAdmission`] that states
    /// `release`, run on the fold thread. The slot it held (one of [`MAX_EXTRA_SYMBOLS`]) is free for the next
    /// symbol, and the engine forgets everything `Self::admit_symbol` wrote for it: the `extra_symbols` entry,
    /// the grid row, the margin row, the account's contract value and (for a symbol quoted in another currency)
    /// its place in the rate book and the currency's rate once no symbol is quoted in it, and the symbol's
    /// marks, which are market data an old stamp must not bring back as the first mark of a later admission.
    ///
    /// **Refused with a named reason and NO state change** unless the engine is quiet in the symbol:
    /// `empty-symbol`, `mounted-symbol` (the engine's own symbol is no slot), `not-admitted`,
    /// `declared-symbol` (only an `on_demand` grid row is an admission; a leg declared at assembly and a combo
    /// leg are configuration), `holds-position` (a non-flat position on any leg), `has-live-order` (an order in
    /// the symbol, by name, that has not ended: a pre-ack one counts), and `recently-traded` (an order of this
    /// engine's own registering was created in the last [`UNADMIT_QUIET_MS`], so a venue's late fill for a
    /// cancel that raced it could still arrive, and a fill for a symbol the engine does not accept is dropped).
    /// Names compare ASCII-case-insensitively, the side that refuses more. A flat position ENTRY the symbol
    /// leaves behind (size 0) is kept: it carries nothing and the realized PnL is in the ledger's totals.
    ///
    /// ⚠ A function of FOLDED state and the engine clock only (positions, the registry, the grid rows, `now_ms`),
    /// never of a mark, a book the core keeps outside the fenced state (an armed conditional, a held exit) or the
    /// node: those are not rebuilt faithfully by a replay, and a verdict that read one would differ on it. The
    /// node's door checks them on the published snapshot before it sends the statement; an order the core fires
    /// for a symbol released since is denied `symbol-not-admitted`, which is the safe end.
    ///
    /// COLD: once per release, never per message. Replay-safe: every input rides the journaled command.
    pub fn unadmit_symbol(&mut self, symbol: &str) -> UnadmitOutcome {
        if symbol.trim().is_empty() {
            return UnadmitOutcome::Refused("empty-symbol");
        }
        if symbol == self.symbol {
            return UnadmitOutcome::Refused("mounted-symbol");
        }
        if !self.extra_symbols.iter().any(|s| s == symbol) {
            return UnadmitOutcome::Refused("not-admitted");
        }
        let name = vike_marketdata::Symbol::new(symbol);
        if !self.gate.limits.symbol_rows.grid(name).is_some_and(|row| row.on_demand) {
            return UnadmitOutcome::Refused("declared-symbol");
        }
        if self.account.positions.iter().any(|((k, _), entry)| {
            k.symbol.as_str().eq_ignore_ascii_case(symbol) && entry.size != 0.0
        }) {
            return UnadmitOutcome::Refused("holds-position");
        }
        let mut quiet = true;
        for mo in self.registry.values().filter(|mo| mo.request.symbol.eq_ignore_ascii_case(symbol))
        {
            if !mo.status.is_terminal() {
                return UnadmitOutcome::Refused("has-live-order");
            }
            quiet &= mo
                .created_ms
                .is_none_or(|created| self.now_ms.saturating_sub(created) >= UNADMIT_QUIET_MS);
        }
        if !quiet {
            return UnadmitOutcome::Refused("recently-traded");
        }
        let kept: Vec<vike_marketdata::Symbol> =
            self.extra_symbols.iter().filter(|s| **s != name).copied().collect();
        self.set_extra_symbols(kept);
        // the release empties the symbol's row; the row keeps its number, so a re-admission takes it again
        self.gate.limits.symbol_rows.remove_grid(name);
        self.gate.limits.symbol_rows.remove_initial_margin(name);
        let key = self.instrument(name);
        self.account.forget_symbol(key);
        self.price_board.forget(key);
        // a contract value and a cell gone: the valuation table catches up (`Self::sync_valuation_slots`' list)
        self.sync_valuation_slots();
        self.venue_reported_positions.remove(&name);
        self.nothing_to_reduce.retain(|claim| claim.symbol != name);
        // its grid row gone, the client holds it on the lot the engine falls back to (none, mostly)
        self.state_lot(name);
        UnadmitOutcome::Released
    }

    /// The currency half of an admission of the MOUNTED symbol (`Self::admit_symbol`): the symbol the
    /// engine was started on, quoted in a currency other than the ledger's. `Ok(())` when there is
    /// nothing to book (the admission names the ledger's own currency) or the rate was taken; the
    /// refusal word otherwise, with nothing written but the jump memory (`Account::admit_quoted`).
    ///
    /// The mount's unit is what its grid row already held (the mount's configuration, `Account::new`'s
    /// values, else the default), never the admission's `contract_value`: the mount takes no contract
    /// value from an admission, and a refresh keeps the unit the first one fixed. Cold: once per
    /// admission.
    fn rate_mounted_symbol(&mut self, a: &crate::SymbolAdmission) -> Result<(), &'static str> {
        let Some(currency) = self.quote_currency_of(a)? else { return Ok(()) };
        // the admission is the MOUNTED symbol's (`admission`'s mounted arm)
        self.admit_quote_rate(self.symbol, currency, a.quote_rate.zip(a.rate_as_of_ms))
    }

    /// **The numbered door of a quote rate** (decision 0243): `rate = (units, observed_at_ms)` for `symbol`, quoted
    /// in `currency`, judged at the engine's clock by `Account::admit_quoted` (its words: `no-quote-rate`,
    /// `quote-rate-future`, `quote-rate-stale`, `quote-currency-changed`, `quote-rate-jump`, `quote-rate-range`), its
    /// unit the value the account held for it the first time it is booked foreign, kept after; then the valuation
    /// table catches up. Typed in, so a history core's run reads no text per rate (`vike_core::history::CoreStepper::conversion`),
    /// and the by-name mount arm ([`Self::admit_symbol`]) judges through this same body. `Err` the refusal word,
    /// nothing written but the jump memory.
    ///
    /// How often: once per conversion bar a history core takes (cold beside its bars), once per mount admission.
    ///
    /// # Errors
    /// `account-currency-unset` when the engine was never told its currency, else what `Account::admit_quoted` says.
    pub fn admit_quote_rate(
        &mut self,
        symbol: vike_marketdata::Symbol,
        currency: vike_model::Asset,
        rate: Option<(f64, i64)>,
    ) -> Result<(), &'static str> {
        // Every rate is "account-currency units per one unit of `currency`": against a currency the engine
        // was never TOLD it is a number in an unknown unit (`admit_symbol`, the same word).
        if !self.account_currency_known() {
            return Err("account-currency-unset");
        }
        let base = (!self.account.is_foreign_quoted(symbol))
            .then(|| self.account.contract_value_of_key(symbol));
        let taken =
            self.account.admit_quoted(symbol, currency, base, rate, self.quote_asset, self.now_ms);
        // a rate taken rewrote contract values: the valuation table catches up (`Self::sync_valuation_slots`' list)
        self.sync_valuation_slots();
        // ...and the client hears the rate that stands (`Self::state_quote_rate`, cold)
        if taken.is_ok() {
            self.state_quote_rate(symbol);
        }
        taken
    }

    /// DECLARE the engine's MOUNTED symbol as quoted in `currency`, a currency other than the ledger's,
    /// with no rate yet (decision 0183, the mounted-symbol amendment): a EUR account mounted on
    /// `EURUSD` declares `USD`. The node calls it at assembly, right after
    /// [`Self::set_account_currency`], so an engine whose ledger is not in its mount's money is never
    /// open to an order priced at par: until the first admission of the mount carries a rate
    /// (`Self::admit_symbol`), the mount is stale by `Account::quote_leg`, an OPENING order on it is
    /// denied `quote-rate-stale` and a covered reduce passes. Configuration like `set_account_currency`,
    /// not a command and not journaled; what a replay needs rides the snapshot (`EngineSnapshotAccount::fx`).
    ///
    /// The code is read once here (`vike_model::currency_asset`: trimmed, upper case).
    /// `Err` (nothing changed): `quote-currency-missing` for an empty code, `account-currency-unset` when the
    /// engine was never told its currency (the rate's unit), and what `Account::declare_quoted` says.
    /// A code equal to the ledger's own is `Ok` and declares nothing: the mount is in the ledger's
    /// money and needs no rate.
    pub fn declare_mount_quote_currency(&mut self, currency: &str) -> Result<(), &'static str> {
        let Some(code) = vike_model::currency_asset(currency) else {
            return Err("quote-currency-missing");
        };
        if !self.account_currency_known() {
            return Err("account-currency-unset");
        }
        if code == self.quote_asset {
            return Ok(());
        }
        let base = self.account.contract_value_of_key(self.symbol);
        let declared = self.account.declare_quoted(self.symbol, code, base, self.quote_asset);
        // the mount's contract value may have moved: the valuation table catches up
        self.sync_valuation_slots();
        declared
    }

    /// An admission's `initial_mark` becomes `symbol`'s first price, and only when the engine holds none
    /// for it (a tick that already priced the symbol is never overwritten by an older observation). A
    /// price that is not finite and positive is ignored, like a bad `initial_margin_requirement`. Written to the
    /// board's weakest rung AND as the account mark's last price (`Self::write_last_price`): the account mark is what a
    /// snapshot carries (and `from_snapshot` re-seeds the board from), so a replay that starts from a Snapshot taken
    /// after the command holds the same mark.
    /// COLD: one call per admission.
    ///
    /// ⚠ **On the board it is the WEAKEST price, the last rung, never the venue-mark rung.** The seed is a
    /// price the node SAW (a quote's mid, a print), not a mark the venue states. The node's `PriceBoardConfig` has no
    /// freshness window, so a value in the mark rung never ages and outranks every live quote for ever: a venue
    /// that states no mark of its own (fxcm, oanda, ig, ctrader, dukascopy, ibkr: no mark stream, no reconcile
    /// mark, fills with `mark_price: None`) valued its admitted pair at the price of the admission, and the
    /// gate judged the next order's collar and notional against it (the CI box, fxcm, 2026-10-28: a held pair's
    /// unrealized PnL stayed at the spread of the entry while the market moved 17 pips). In the last rung the
    /// first quote, trade or mark replaces it, and until then it is still a price ("never priced since boot"
    /// and `no-reference-price` stay what they were).
    ///
    /// Stamped with the time the price was MADE (`made_ms`, `SymbolAdmission::initial_mark_ms`) when the door
    /// stated one, never later than this fold; with none, at this fold.
    fn seed_initial_mark(
        &mut self,
        symbol: vike_marketdata::Symbol,
        initial_mark: Option<f64>,
        made_ms: Option<i64>,
    ) {
        let key = self.instrument(symbol);
        if let Some(px) = initial_mark
            && px.is_finite()
            && px > 0.0
            && self.resolved_position_price(key, 0.0, &self.price_config).is_none()
        {
            let ts = made_ms.map_or(self.now_ms, |t| t.min(self.now_ms));
            self.price_board.set_bar_close(key, px, ts);
            self.write_last_price(key, px, crate::account::MarkSource::TradeTick, ts);
        }
    }

    /// The foreign currency an admission puts its symbol in, if any: `Ok(None)` for a symbol quoted in
    /// the account's own currency (the admission names none, or names `quote_asset`), `Ok(Some(currency))`
    /// for one quoted in another, and the refusal word for a currency that cannot be taken as given.
    /// **An admission that carries a rate and no currency is refused, and so is one that drops the
    /// currency a symbol was admitted under**: an absent currency is never read as the account's.
    ///
    /// Codes are compared as the values they are: the admission's is in `vike_model::currency_code`'s
    /// spelling (`SymbolAdmission::quote_currency`), as [`Self::quote_asset`] is, so one currency is one
    /// rate row whatever the caller typed.
    fn quote_currency_of(
        &self,
        a: &crate::SymbolAdmission,
    ) -> Result<Option<vike_model::Asset>, &'static str> {
        let held = self.account.is_foreign_quoted(vike_marketdata::Symbol::new(&a.symbol));
        match a.quote_currency {
            None if a.quote_rate.is_some() || a.rate_as_of_ms.is_some() || held => {
                Err("quote-currency-missing")
            }
            None => Ok(None),
            Some(currency) if currency == self.quote_asset => {
                if held {
                    Err("quote-currency-changed")
                } else {
                    Ok(None)
                }
            }
            Some(currency) => Ok(Some(currency)),
        }
    }

    /// TELL the engine the currency its ledger is in: the account's own, the one every
    /// foreign-quoted symbol's rate is expressed in. The node calls it at assembly for an account
    /// that converts a quote currency: today OANDA on its `demo` tier with an account-wide exposure
    /// ceiling armed, whose account summary states the currency (ctrader's deposit asset and ig's
    /// account list are decision 0183 item 1's other sources and are not wired); until it has, a
    /// symbol quoted in another currency is refused (`account-currency-unset`) and
    /// [`Self::quote_asset`] is only the constructor's guess.
    ///
    /// The code is read once here (`vike_model::currency_asset`: trimmed, upper case). Refused (`Err`, nothing
    /// changed) when it names
    /// nothing (`account-currency-empty`) or when this ledger already holds foreign-quoted symbols whose
    /// rates are expressed in a different currency (`account-currency-changed`): re-labelling the unit
    /// under a standing rate book would make every rate in it wrong at once. Telling it the
    /// currency it already has is a no-op. Not a command and not journaled: it is assembly
    /// configuration like [`Self::tier`]; what a replay needs of it rides the snapshot
    /// (`Self::account_currency_known`).
    pub fn set_account_currency(&mut self, currency: &str) -> Result<(), &'static str> {
        let Some(code) = vike_model::currency_asset(currency) else {
            return Err("account-currency-empty");
        };
        if self.account.fx_account_currency().is_some_and(|held| held != code) {
            return Err("account-currency-changed");
        }
        self.quote_asset = code;
        self.account_currency_set = true;
        self.refresh_ledger_currency();
        Ok(())
    }

    /// Say that the currency [`Self::set_account_currency`] was just told is only the ruling's ASSUMED USD (decision 0189),
    /// not the venue's word, so the published block can say so (`VenueBlock::currency_assumed`). Configuration like
    /// [`Self::tier`]: not a command, not journaled, not in the snapshot, and nothing folds on it; the assembly that
    /// told the currency tells this at every start. Telling the currency again as stated is `false`.
    pub fn set_account_currency_assumed(&mut self, assumed: bool) {
        self.account_currency_assumed = assumed;
    }

    /// Whether this engine's currency is only the ruling's ASSUMED USD ([`Self::set_account_currency_assumed`]).
    #[must_use]
    pub fn account_currency_assumed(&self) -> bool {
        self.account_currency_assumed
    }

    /// Say that this account's VENUE holds a TIME-only release itself (decision 0267's 2.6: IBKR's `goodAfterTime`
    /// on its socket backend). Set once at assembly from the gatewayhub's adapter start
    /// (`AdapterBind::native_time_release`); read by the core's held-release branch, never on the per-message path.
    /// Not a command and not journaled as one; carried in [`crate::EngineSnapshot::native_time_release`] (not hashed)
    /// so a replay core rebuilt from a `Snapshot` decides as the live engine did, while a boot restore onto the mounted
    /// engine keeps the mount's word. `false` (the constructor's): the core holds every release.
    pub fn set_native_time_release(&mut self, native: bool) {
        self.native_time_release = native;
    }

    /// Size the window of fold days [`Self::journal_snapshot`] keeps of the two trade-id sets to the node's
    /// reconcile read-back, `config.reconcile_lookback_ms` (`crate::account::fill_window::window_days`). Set once
    /// at assembly by the core (`vike_core::CoreConfig::reconcile_lookback_ms`); configuration, not a command.
    pub fn size_fill_window(&mut self, reconcile_lookback_ms: i64) {
        self.fill_window_days = crate::account::fill_window::window_days(reconcile_lookback_ms);
    }

    /// Whether this account's venue holds a time-only release itself ([`Self::set_native_time_release`]).
    #[must_use]
    pub fn native_time_release(&self) -> bool {
        self.native_time_release
    }

    /// TELL the engine its tier: what an order to it goes to (decision 0156). The mount calls it once,
    /// at assembly, for every engine it builds (`demo`, `live` and `paper` alike). Beyond writing
    /// [`Self::tier`] it records that the tier is a STATEMENT, which is what puts a `paper` tier into
    /// the journal's snapshot (`EngineSnapshot::tier`); the field alone stays a seed. Configuration
    /// like [`Self::set_account_currency`]: not a command and not journaled as one.
    pub fn set_tier(&mut self, tier: vike_model::AccountTier) {
        self.tier = tier;
        self.tier_set = true;
    }

    /// The tier this engine was TOLD (or runs at, when that is not `Paper`), `None` for an engine
    /// nobody told: [`Self::tier`] without the `Paper` SEED passing for a statement. It is the one
    /// answer to "may this engine be treated as a simulated book", because `Some(Paper)` is proof
    /// (the mount said so) and the seed is not: an engine around a real client whose builder forgot
    /// [`Self::set_tier`] reads `None` here, so a check that relaxes for paper stays strict for it.
    /// [`Self::snapshot_state`] writes exactly this to [`crate::EngineSnapshot::tier`], so a replay
    /// core rebuilt from a snapshot reads what the live engine read.
    pub fn stated_tier(&self) -> Option<vike_model::AccountTier> {
        (self.tier_set || self.tier != vike_model::AccountTier::Paper).then_some(self.tier)
    }

    /// Whether this engine's account currency is a STATEMENT and not the constructor's guess: the
    /// node told it ([`Self::set_account_currency`]), or [`Self::quote_asset`] is anything but the
    /// guess (`"USDT"`) however it got there. A symbol quoted in another currency is admitted only
    /// when it is (`account-currency-unset`): three behaviours key on the label (`apply_account_state`'s
    /// balance pick, the commission rule for a commission in the account's currency, the foreign-versus-par test of
    /// an admission) and each fails QUIETLY on the wrong one. A function of `quote_asset` and one
    /// snapshotted flag, so a replay from a `Snapshot` takes the verdict the live engine took.
    pub fn account_currency_known(&self) -> bool {
        self.account_currency_set || self.quote_asset != super::DEFAULT_QUOTE_ASSET
    }

    /// The CURRENCY GROUP this engine's money is summed in across engines (decision 0183, item 13):
    /// every engine books in its own account's currency, and a total across engines may add only
    /// figures of one currency. EMPTY for the dollar group (`USD`, `USDT`, an empty code, and an
    /// engine whose currency nobody told, [`Self::account_currency_known`] being false: every engine of
    /// today's nodes), else the upper-cased code. Compared by value, so two engines are in one
    /// group exactly when their keys are equal.
    ///
    /// Called by `vike_core::snapshot::build` once per engine per publish, so it is a COPY of a key
    /// kept in the engine: it takes no allocation and no intern lookup (interning a `Symbol` hashes
    /// and probes this thread's map, and takes the table's lock on the thread's first sight of a text). The key is derived once, where the currency is
    /// written: [`Self::set_account_currency`], [`Self::from_snapshot`] and the constructor (the dollar
    /// group). ⚠ Not where `quote_asset` is written directly: that field is read by other code and
    /// stays public, but a currency is SAID through `set_account_currency`.
    #[must_use]
    pub fn ledger_currency_key(&self) -> crate::Interned {
        self.ledger_currency
    }

    /// Derive [`Self::ledger_currency_key`]'s key from `quote_asset` and the told flag. Interns (cold).
    pub(super) fn refresh_ledger_currency(&mut self) {
        let code = self.quote_asset;
        self.ledger_currency = if !self.account_currency_known()
            || code == vike_model::Asset::USD
            || code == vike_model::Asset::USDT
        {
            crate::Interned::default()
        } else {
            crate::Interned::from(code.word())
        };
    }

    /// Why this engine refuses an order on `symbol` BEFORE the gate prices it, or `None` (decision 0173), by
    /// [`vike_risk::symbol_refusal`] over what this engine admits ([`Self::accepts_symbol_key`]):
    /// `symbol-not-admitted` when [`vike_model::RiskLimits::deny_unadmitted_symbols`] is set (the mount
    /// sets it for the venues whose adapter signs each order on its own symbol) and the symbol is
    /// neither this engine's own nor one it was told about (`extra_symbols`). Without it the order is
    /// rounded onto the MOUNTED symbol's grid and signed: a refused or lost `AdmitSymbol` must stop an
    /// order, not degrade it. An empty symbol is the mounted one (the adapters read it so).
    ///
    /// The ONE gather of that law: every order asks it with its own symbol, and `vike_core`'s runtime mount asks it
    /// with the mount's symbol, so a strategy whose every order this would deny is refused before it starts.
    ///
    /// ⚠ Deliberately a function of FOLDED state only (the flag and the symbol set), never of a mark:
    /// marks are not journaled, so a verdict that read one would differ on replay and break the
    /// determinism fence. The node's door asks for a price before it sends an opening order.
    ///
    /// COLD: one call per order and per runtime mount, never per market message.
    #[inline]
    pub fn symbol_denial(
        &self,
        symbol: vike_marketdata::Symbol,
    ) -> Option<vike_model::RefusalOrderDenial> {
        vike_risk::symbol_refusal(&self.gate.limits, symbol, || self.accepts_symbol_key(symbol))
    }

    /// **A spot (CASH) account cannot sell more base than it holds** (crypto spot cannot short: the owner,
    /// 2026-11-08): why this engine refuses `request` before the gate, or `None`. On a symbol whose margin mode
    /// is [`vike_model::MarginMode::Cash`] ([`crate::Account::default_margin_mode_of`]: a spot pair's admitted
    /// row, #3026's "spot as Cash", which the snapshot carries), a SELL larger than the long the book holds
    /// less every live sell already out on that symbol (each locks its base at a spot venue) is refused in
    /// words. Every path that submits through [`Self::submit_order`] meets it: the node's door, a strategy, a
    /// core fire, and the paper book under the engine; a modify that raises a sell asks it too (`gate_modify`, with
    /// this order's own quantity left out of what is out), and a modify's replacement leaves out the order it replaces
    /// ([`Self::replacing`]). A leg of a linked group ([`Self::linked_exits`]: one order list or bracket) is
    /// judged with its group's live legs as ONE claim, the group's largest set (a ladder's stop, or its
    /// targets together), never the sum of every leg; an unlinked order counts every live sell as before.
    /// A sell within the holding, a buy and every symbol that is not `Cash` (a perp, a margin account) are
    /// untouched. The verdict and its words are [`vike_risk::cash_oversell_refusal`], the one the backtest's
    /// `OrderBrokerSimulator` asks too; this method gathers what it reads.
    ///
    /// ⚠ FOLDED state only, as [`Self::symbol_denial`]: the admitted row, the positions and the registry, so a
    /// replay gives the same verdict. COLD: one call per order, never per market message; a buy, or an engine
    /// with no margin-mode row at all, costs a compare (`#[inline]`: in its caller's frame).
    #[inline]
    pub(super) fn cash_oversell_denial(
        &self,
        request: &vike_model::OrderRequest,
    ) -> Option<vike_risk::RefusalExecutionRisk> {
        let symbol =
            if request.symbol.is_empty() { mounted_symbol(self.symbol) } else { request.symbol };
        // by the handle: the text door (`default_margin_mode_of`) read the name and interned it again, out of line
        if request.side >= 0
            || self.account.default_margin_mode_of_key(symbol) != vike_model::MarginMode::Cash
        {
            return None;
        }
        self.cash_sell_denial(request, symbol)
    }

    /// [`Self::cash_oversell_denial`] of a sell of a `Cash` `symbol`.
    #[inline(never)]
    fn cash_sell_denial(
        &self,
        request: &vike_model::OrderRequest,
        symbol: vike_marketdata::Symbol,
    ) -> Option<vike_risk::RefusalExecutionRisk> {
        let linked = self.linked_exits.as_ref();
        let in_group = |order_client_id: &OrderIdKey| {
            linked.is_some_and(|l| l.sets.iter().flatten().any(|c| c == order_client_id))
        };
        // what is left of `order_client_id`, the order `mo`, when it is a live sell of this symbol other than the judged
        let live_sell = |mo: OrderFigures<'_>| {
            let r = mo.request;
            (mo.status.is_live()
                && r.side < 0
                && r.order_client_id != request.order_client_id
                && self.replacing != Some(r.order_client_id)
                && (r.symbol == symbol || (r.symbol.is_empty() && self.symbol == symbol)))
                .then(|| (r.qty - mo.filled_qty).max(0.0))
        };
        // `compensated_sum`, as the backtest's twin: vike-execution keeps no naive float fold (`parity_fold_gate`).
        let out = vike_math::summation::compensated_sum(
            self.registry
                .live()
                .filter(|mo| !in_group(&mo.request.order_client_id))
                .filter_map(live_sell),
        );
        // A linked leg claims, with its group's live legs, the group's largest set (`LinkedExits`).
        let named_sell = |order_client_id: &OrderIdKey| {
            let at = self.registry.get_index_of(order_client_id)?;
            live_sell(self.registry.figures_at(at)?)
        };
        let live: Option<Vec<f64>> = linked.map(|l| {
            let sum = |set: &Vec<OrderIdKey>| {
                vike_math::summation::compensated_sum(set.iter().filter_map(&named_sell))
            };
            l.sets.iter().map(sum).collect()
        });
        let group = live.as_deref().zip(linked.map(|l| l.own));
        vike_risk::cash_oversell_refusal(
            self.gate_position_size_of_key(symbol),
            out,
            group,
            request.qty,
            self.gate.limits.grid_for(symbol).lot_size,
        )
    }

    /// Whether [`Self::cash_overbuy_denial`] judges `request`: a paper cash BUY, which it values at marks and
    /// resolver-priced margins (data a journal does not hold: `Engine::market_dependent`). Every other order it lets
    /// through without a price.
    #[inline]
    pub(super) fn cash_overbuy_reads_prices(&self, request: &vike_model::OrderRequest) -> bool {
        let symbol =
            if request.symbol.is_empty() { self.symbol.as_str() } else { request.symbol.as_str() };
        // shortcut: on live a second over-cash buy meets only the broker (the gate sees the spend only when the engine
        // adopts the venue's balance whole, decision 0338's known gap), until the live cash buy law of the plans'
        // `specs/2026-12-22-live-cash-buy-spec.md` lands and this rule judges a live `Cash` book too.
        request.side > 0
            && self.stated_tier() == Some(vike_model::AccountTier::Paper)
            && self.account.default_margin_mode_of(symbol) == vike_model::MarginMode::Cash
    }

    /// **A PAPER spot (CASH) book cannot buy more than its free cash pays for, the commission included** (the owner,
    /// 2026-11-16: the backtest, the simulator and the paper book refuse it as a spot venue does): why this engine
    /// refuses `request` before the gate, or `None`. A paper book keeps its balance as a DELTA (seed, realized PnL,
    /// commissions), so the coins it holds were never paid out of it, and the gate's margin lane leaves a `Cash` position
    /// of a `Delta` book out ([`Self::cross_margin_in_use`] charges one whole only where an `Authoritative` equity
    /// values it whole). Free cash is
    /// [`vike_risk::cash_free`] of the four terms its doc lists, gathered here (the margin of the live orders by
    /// [`Self::live_order_margin_on`]); the buy costs [`vike_risk::cash_buy_cost`] at its own price, else the
    /// market's, with the taker commission of [`Self::commission_schedule`].
    /// Refused in [`vike_model::RefusalOrderDenial::CashOverbuy`]'s words with both figures; the verdict is
    /// [`vike_risk::cash_overbuy_refusal`], and this method gathers what it reads.
    ///
    /// Untouched: a sell, a symbol that is not `Cash`, a buy with no price to judge it at, and every engine whose
    /// tier is not a STATED paper ([`Self::stated_tier`]): a live venue refuses from its own wallet.
    /// Asked by every submit (`submit_order`, the batch, `judge_whole`) and by a modify that raises a buy's
    /// quantity or limit (`gate_modify`, this order's own cost left out of the buys already out). COLD: one call
    /// per order (`#[inline]`: an order it lets through is that test, in its caller's frame).
    #[inline]
    pub(super) fn cash_overbuy_denial(
        &self,
        request: &vike_model::OrderRequest,
    ) -> Option<vike_risk::RefusalExecutionRisk> {
        if !self.cash_overbuy_reads_prices(request) {
            return None;
        }
        self.cash_buy_denial(request)
    }

    /// [`Self::cash_overbuy_denial`] of a paper cash buy.
    #[inline(never)]
    fn cash_buy_denial(
        &self,
        request: &vike_model::OrderRequest,
    ) -> Option<vike_risk::RefusalExecutionRisk> {
        /// The symbol `r` names; an empty one is the mounted `own` (`Self::symbol_denial`'s doc).
        fn named(
            r: &vike_model::OrderRequest,
            own: vike_marketdata::Symbol,
        ) -> vike_marketdata::Symbol {
            if r.symbol.is_empty() { own } else { r.symbol }
        }
        let cash = |s: &str| self.account.default_margin_mode_of(s) == vike_model::MarginMode::Cash;
        let symbol = named(request, self.symbol);
        let config = &self.price_config;
        // An order's own price (a limit's, else a stop's trigger; a market order states none), else its symbol's market
        // price.
        let price_of = |r: &vike_model::OrderRequest| {
            r.stated_price().or_else(|| {
                self.resolved_position_price(self.instrument(named(r, self.symbol)), 1.0, config)
            })
        };
        // Every `Cash` holding at its price (a delta balance never paid for it), and the margin the account's
        // derivatives hold: their positions and their live orders, each at `vike_risk::cash_margin_rate`.
        let held = self
            .resolved_margin_in_use_by(config, |(k, _), _| cash(k.symbol.as_str()).then_some(1.0));
        let rate = |s| vike_risk::cash_margin_rate(Some(&*self.gate.limits), s, symbol);
        let margin = self.resolved_margin_in_use_by(config, |(k, _), _| {
            (!cash(k.symbol.as_str())).then(|| rate(k.symbol))
        }) + self
            .live_order_margin_on(config, rate, &request.order_client_id, |s| !cash(s));
        // `compensated_sum`: vike-execution keeps no naive float fold (`parity_fold_gate`).
        let out = vike_math::summation::compensated_sum(self.registry.live().filter_map(|mo| {
            let r = mo.request;
            let on = named(r, self.symbol);
            let counted = mo.status.is_live()
                && r.side > 0
                && r.order_client_id != request.order_client_id
                && self.replacing != Some(r.order_client_id)
                && cash(&on);
            let left = (r.qty - mo.filled_qty).max(0.0);
            let value = self.account.contract_value_of_key(on);
            counted.then(|| price_of(r).map_or(0.0, |px| value.gross_notional(left, px)))
        }));
        let px = price_of(request)?;
        let value = self.account.contract_value_of_key(symbol);
        let commission = self
            .commission_schedule
            .map_or(0.0, |f| f.commission_on(false, request.qty, px, value));
        let cost = vike_risk::cash_buy_cost(value, request.qty, px, commission);
        let equity = self.resolved_equity(self.equity_seed, config);
        let free = vike_risk::cash_free(equity, held, margin, out);
        // the plain comparison first: a cost within the free cash is within its float dust's cap, so the dust's step
        // (one lot's cost) is read only past it (`Self::cash_buy_past_free`)
        if cost > free {
            let scale = equity.max(held).max(margin).max(out);
            return self.cash_buy_past_free(symbol, (px, value), free, cost, scale);
        }
        None
    }

    /// [`Self::cash_buy_denial`] of a buy whose `cost` passes its `free` cash: [`vike_risk::cash_overbuy_refusal`]'s
    /// verdict, its float dust's step what one lot of the buy costs at `px` through `value`, its commission included
    /// (none with no lot; `vike_model::cap_on_step`, decision 0346), `scale` the largest of the free cash's four terms.
    /// The same verdict as judging every buy so: the dust is never negative, so a cost within the free cash is within
    /// its cap, and a NaN one is within neither.
    ///
    /// How often: once per paper cash buy whose cost passes its free cash (a refusal, or float dust at the edge).
    #[cold]
    #[inline(never)]
    fn cash_buy_past_free(
        &self,
        symbol: vike_marketdata::Symbol,
        (px, value): (f64, vike_model::ContractValue),
        free: f64,
        cost: f64,
        scale: f64,
    ) -> Option<vike_risk::RefusalExecutionRisk> {
        let lot_cost = self.gate.limits.grid_for(symbol).lot_size.map_or(0.0, |lot| {
            let commission =
                self.commission_schedule.map_or(0.0, |f| f.commission_on(false, lot, px, value));
            vike_risk::cash_buy_cost(value, lot, px, commission)
        });
        vike_risk::cash_overbuy_refusal(free, cost, scale, lot_cost)
    }

    /// [`Self::cash_oversell_denial`] on every leg a COMBO sells (`side × ratio < 0`, `|ratio| × qty` of the
    /// leg's own symbol), as that leg would meet it as a plain order: the first leg refused refuses the whole
    /// combo ([`vike_risk::RefusalExecutionRisk::Leg`]). The backtest's `OrderBrokerSimulator` asks the same rule per leg, so a
    /// combo is judged alike in both. A bought leg and a leg on a symbol that is not `Cash` (deribit's options
    /// and futures: every combo venue today) are untouched. Asked by the core's combo lowering ahead of
    /// [`vike_risk::RiskGate::check_combo`], where `submit_order` asks the plain rule ahead of the gate. COLD:
    /// once per combo.
    pub fn combo_cash_denial(
        &self,
        request: &vike_model::OrderRequest,
    ) -> Option<vike_risk::RefusalExecutionRisk> {
        request.combo_legs.iter().find_map(|leg| {
            let side = leg.side(request.side);
            if side >= 0 {
                return None;
            }
            let sell = vike_model::OrderRequest {
                symbol: leg.symbol,
                side,
                qty: leg.qty(request.qty),
                combo_legs: Vec::new(),
                ..request.clone()
            };
            self.cash_oversell_denial(&sell).map(|why| vike_risk::RefusalExecutionRisk::Leg {
                symbol: leg.symbol,
                refusal: Box::new(why),
            })
        })
    }

    /// Signed size of one leg (`Both` = the one-way/spot leg; hedge callers pass `Long`/`Short`).
    pub fn position_size(&self, position_side: PositionSide) -> f64 {
        self.position_size_of_key(self.symbol, position_side)
    }

    /// Per-symbol twin of [`Engine::position_size`] (multi-mount), by the INTERNED symbol: no text is read
    /// (`Account::position_entry_key`).
    #[inline]
    pub fn position_size_of_key(
        &self,
        symbol: vike_marketdata::Symbol,
        position_side: PositionSide,
    ) -> f64 {
        self.account
            .position_entry_key(
                vike_model::InstrumentKey { venue: self.venue, symbol },
                position_side,
            )
            .map_or(0.0, |p| p.size)
    }

    /// [`Engine::position_size_of_key`] with the position's average entry price beside it,
    /// `(size, average_price)`, `(0.0, 0.0)` when there is none: what a strategy's broker reads per dispatch
    /// (the size and the average-price read of `vike_model::OrderBroker`) from ONE lookup. The
    /// position's whole key is this engine's typed venue, `symbol` and `position_side`, found as
    /// [`Self::position_size_of_key`] finds it (`Account::position_entry_key`: a few rows scanned, past them the key's
    /// hash). No text is read; the same entry, as a key names one entry by its texts.
    #[inline]
    pub fn position_and_average_of_key(
        &self,
        symbol: vike_marketdata::Symbol,
        position_side: PositionSide,
    ) -> (f64, f64) {
        self.account
            .position_entry_key(
                vike_model::InstrumentKey { venue: self.venue, symbol },
                position_side,
            )
            .map_or((0.0, 0.0), |p| (p.size, p.average_price))
    }

    /// The signed position size the PRE-TRADE GATE's `RiskContext` carries — hedge-mode-aware,
    /// unlike a bare `position_size(PositionSide::Both)`, which sees 0 on a venue reporting
    /// hedge-mode `LONG`/`SHORT` buckets, so `is_covered_reduce` would judge every hedge-mode close
    /// as OPENING and DENY below-min flattens (the #458 anti-stranding floor bypass).
    ///
    /// Law: the one-way `BOTH` bucket when non-zero (hedge buckets never consulted); otherwise the
    /// NET of the hedge buckets (`LONG + SHORT`, signed as the venue recon parsers fold them:
    /// LONG ≥ 0, SHORT ≤ 0). NET is the honest one-number answer for a request that cannot name a
    /// bucket — [`vike_model::OrderRequest`] carries no `position_side`, so which bucket a
    /// hedge-mode order reduces is the VENUE's decision; it errs conservative (a both-buckets
    /// account nets toward 0, so coverage-gated bypasses stay off) while a single-bucket hedge
    /// account gets exactly its bucket size.
    ///
    /// `pub` for `vike_core`'s core-held reduce-only stop, which caps its fire to THIS number so the
    /// order it sends is judged covered on merit, by the same figure the gate judges it with. By the
    /// INTERNED symbol: no text read. Up to `LINEAR_SCAN_ROWS` positions ONE scan reads the three buckets (a key is
    /// unique, so each is one row at most) and ends at a `BOTH` that is not flat, where a flat book took three scans,
    /// `BOTH` then `LONG` and `SHORT`; past that a probe a bucket ([`Self::position_size_of_key`]), the hedge ones only
    /// when `BOTH` is flat. How often: once per order judged, and per core-held stop or funding read.
    #[inline]
    pub fn gate_position_size_of_key(&self, symbol: vike_marketdata::Symbol) -> f64 {
        let positions = &self.account.positions;
        if positions.len() <= crate::account::LINEAR_SCAN_ROWS {
            let (mut long, mut short) = (0.0, 0.0);
            for ((k, side), p) in positions {
                if k.symbol != symbol || k.venue != self.venue {
                    continue;
                }
                match side {
                    PositionSide::Both if p.size != 0.0 => return p.size,
                    PositionSide::Both => {}
                    PositionSide::Long => long = p.size,
                    PositionSide::Short => short = p.size,
                }
            }
            return long + short;
        }
        let both = self.position_size_of_key(symbol, PositionSide::Both);
        if both != 0.0 {
            return both;
        }
        self.position_size_of_key(symbol, PositionSide::Long)
            + self.position_size_of_key(symbol, PositionSide::Short)
    }

    /// The position size a `reduce_only` order's COVERAGE is judged against: the book's own
    /// [`Self::gate_position_size_of_key`], or - only when that is FLAT and the order is flagged
    /// `reduce_only` - the venue's net position for `symbol` from the last reconcile pass
    /// ([`Self::venue_reported_positions`]).
    ///
    /// ⚠ Why it cannot be wider. `is_covered_reduce` (the one predicate the gate's account-exposure
    /// bypass reads) still demands DIRECTION and COVERAGE, so a venue position of the SAME sign as
    /// the order, or smaller than its qty, covers nothing, and an order that is not flagged
    /// `reduce_only` never borrows the evidence: a reduce-only order cannot grow exposure at the
    /// venue (binance and bybit reject it), and the evidence says there is something to reduce.
    /// ⚠ The evidence is at most one pass old; an engine that has since closed the position
    /// locally still reads it, and the venue is then the backstop (it rejects a reduce-only order
    /// on a flat book) - ONLY on a venue whose adapter puts `reduce_only` on the wire
    /// (`vike_model::Venue::clips_reduce_only`; alpaca, ibkr and every venue the table does
    /// not know carry no such backstop, so they borrow NOTHING: fail closed).
    /// ⚠ The evidence is NETTED: the remaining quantity of every OTHER live reduce-only order on
    /// this symbol and SIDE (`judging` is the order being judged, excluded - its own order client id, so a
    /// MODIFY and the registry walks do not count it against itself) is already spoken for, so two
    /// reduce-only SELL 5 orders are not both "covered" by one +5. Documented, not hidden:
    /// `docs/ops/reconcile-on-restart.md`.
    ///
    /// `pub` for vike-core's drain, which judges a strategy's order against the trading status BEFORE it is
    /// minted on this same figure, so it never refuses what the gate would admit. By the order's INTERNED symbol
    /// (typed at the drain): the book's own position read by handle ([`Self::gate_position_size_of_key`]); only a
    /// reduce-only order on a flat book reads the venue's evidence, by the same handle.
    #[inline]
    pub fn cover_position_size_of_key(
        &self,
        symbol: vike_marketdata::Symbol,
        reduce_only: bool,
        side: i32,
        judging: &OrderIdKey,
    ) -> f64 {
        let own = self.gate_position_size_of_key(symbol);
        self.cover_position_size_from_own(own, symbol, reduce_only, side, judging)
    }

    /// [`Self::cover_position_size_of_key`] from the book's own position `own`, already read (its
    /// [`Self::gate_position_size_of_key`] for `symbol`): for `risk_context`, which reads it once for the margin credit
    /// and the cover, not twice. How often: once per order judged on an armed gate.
    #[inline]
    pub(super) fn cover_position_size_from_own(
        &self,
        own: f64,
        symbol: vike_marketdata::Symbol,
        reduce_only: bool,
        side: i32,
        judging: &OrderIdKey,
    ) -> f64 {
        if own != 0.0 || !reduce_only {
            return own;
        }
        self.venue_cover(symbol, side, judging)
    }

    /// [`Self::cover_position_size_of_key`] and an order's `qty` **as the gate reads a reduce**
    /// (`vike_model::reduce_on_lot` on the symbol's grid lot): an order that opposes the position reads both on the
    /// lot, so a close of 0.2 against `0.3 - 0.1`, or of `0.1 + 0.2` against 0.3, on a 0.1 lot is covered here as it is
    /// there. For the readers beside the gate that must not judge a close otherwise than it does: the restart window's
    /// close, an order the journal could not record, the drain's status judgement. Any other order reads both as they
    /// stand, with no grid read.
    #[inline]
    pub fn cover_on_lot_of_key(
        &self,
        symbol: vike_marketdata::Symbol,
        (side, qty, reduce_only): (i32, f64, bool),
        judging: &OrderIdKey,
    ) -> (f64, f64) {
        let position = self.cover_position_size_of_key(symbol, reduce_only, side, judging);
        if !vike_model::is_reducing_direction(side, position) {
            return (position, qty);
        }
        vike_model::reduce_on_lot(side, position, qty, self.gate.limits.lot_for(symbol))
    }

    /// [`Self::cover_position_size_of_key`] past a flat book, for a `reduce_only` order: the venue's reported position net
    /// of the other live reduce-only orders on its side. Cold: a reduce-only order on a flat book.
    #[cold]
    fn venue_cover(&self, symbol: vike_marketdata::Symbol, side: i32, judging: &OrderIdKey) -> f64 {
        if !self.venue.clips_reduce_only() {
            return 0.0;
        }
        let venue = self
            .venue_reported_positions
            .get(&symbol)
            .copied()
            .filter(|q| q.is_finite())
            .unwrap_or(0.0);
        if !vike_model::is_reducing_direction(side, venue) {
            return venue; // same sign: covers nothing anyway (`is_covered_reduce` decides)
        }
        let spoken_for: f64 = self
            .registry
            .live()
            .filter(|mo| {
                mo.request.order_client_id != *judging
                    && mo.status.is_live()
                    && mo.request.reduce_only
                    && mo.request.side == side
                    && mo.request.symbol == symbol
            })
            .map(|mo| mo.request.qty - mo.filled_qty)
            .filter(|r| r.is_finite() && *r > 0.0)
            .sum();
        let net = venue + side as f64 * spoken_for;
        if net * venue <= 0.0 { 0.0 } else { net }
    }

    /// Gross notional across ALL legs of this engine's symbol at the current mark — SUMS abs()
    /// values, never nets LONG against SHORT. 0.0 if no mark recorded yet.
    ///
    /// Each leg is `ContractValue::gross_notional` at the mark, the money the gate counts: a
    /// multiplier scales it and an inverse contract is its face, the price never entering. It read
    /// `|size| · mark` with no contract value until the owner's ruling of 2026-11-09, and the frozen
    /// `fixtures/r5/hub.json` `lifecycle_full` scenario (multiplier 5) had pinned that bug; its one
    /// expected value was corrected then (`fixtures/README.md`'s "Owner-ruled corrections").
    pub fn total_exposure(&self) -> f64 {
        let own = self.instrument(self.symbol);
        let mark = self.account_mark(own).unwrap_or(0.0);
        let value = self.account.contract_value_of_key(self.symbol);
        // compensated_sum, insertion order
        vike_math::summation::compensated_sum(
            self.account
                .positions
                .iter()
                .filter(|((k, _ps), _)| *k == own)
                .map(|(_, pos)| value.gross_notional(pos.size, mark)),
        )
    }

    /// Per-symbol account mark ([`Self::account_mark`]), `0.0` with none (pub for the runtime's per-mount ctx).
    pub fn mark_of(&self, symbol: vike_marketdata::Symbol) -> f64 {
        self.account_mark(self.instrument(symbol)).unwrap_or(0.0)
    }

    // --- mark health: which open positions can't be valued, and why ---

    /// Open positions this engine has NO usable price for — resolver-`Missing` even with the
    /// last-known floor (the cell is empty or every slot is dead). Each `(venue, symbol,
    /// position_side)` is one leg; FLAT legs (size 0, the entry a closed position leaves behind)
    /// are excluded, as in the snapshot's `missing_price_instruments`. Read-only; cold path only.
    ///
    /// Independent of [`crate::price_board::PriceBoardConfig::stale_fallback`]: a position priced off a
    /// stale-but-present value is NOT missing — it is reported by [`Self::stale_marks`] — so the
    /// two sets never overlap.
    pub fn missing_marks(
        &self,
        config: &crate::price_board::PriceBoardConfig,
    ) -> Vec<(String, String, PositionSide)> {
        self.account
            .positions
            .iter()
            .filter(|(_k, p)| p.size != 0.0)
            .filter(|((k, _side), p)| {
                matches!(
                    self.price_board.classify(*k, p.size >= 0.0, self.now_ms, config),
                    crate::price_board::MarkStatus::Missing
                )
            })
            .map(|((k, side), _p)| (k.venue.word().to_string(), k.symbol.to_string(), *side))
            .collect()
    }

    /// Open positions this engine is valuing off a STALE last-known price — priced, but every slot
    /// is past its freshness window (only possible once a caller sets a freshness window on `config`;
    /// empty under the permissive default). Each [`StaleMark`] carries the source and age so an
    /// operator sees "we're marking this off a 4-minute-old trade". Excludes FLAT legs, like
    /// [`Self::missing_marks`]. Independent of `stale_fallback` — staleness is reported whether or
    /// not valuation is configured to fall back to it. Read-only; cold path only.
    pub fn stale_marks(&self, config: &crate::price_board::PriceBoardConfig) -> Vec<StaleMark> {
        self.account
            .positions
            .iter()
            .filter(|(_k, p)| p.size != 0.0)
            .filter_map(|((k, side), p)| {
                match self.price_board.classify(*k, p.size >= 0.0, self.now_ms, config) {
                    crate::price_board::MarkStatus::Stale { source, age_ms, .. } => {
                        Some(StaleMark {
                            venue: k.venue,
                            symbol: k.symbol,
                            position_side: *side,
                            source,
                            age_ms,
                        })
                    }
                    _ => None,
                }
            })
            .collect()
    }

    // --- per-symbol exposure (resolver-priced, one-price law) ---

    /// Per-symbol `(symbol, net_qty, net_notional)` exposure across this engine's open positions,
    /// aggregating hedge legs of the same symbol. `net_qty` is the signed size sum (no price);
    /// `net_notional` is the signed resolver-priced notional — an unpriceable leg adds 0 to the
    /// notional while its qty still counts. Symbols in `positions` insertion order. Read-only; cold
    /// path only — the GUI's per-symbol exposure row.
    pub fn exposure_by_symbol(
        &self,
        config: &crate::price_board::PriceBoardConfig,
    ) -> Vec<(String, f64, f64)> {
        let mut out: IndexMap<String, (f64, f64)> = IndexMap::new();
        for ((k, _side), p) in self.account.positions.iter() {
            if p.size == 0.0 {
                continue;
            }
            let e = out.entry(k.symbol.to_string()).or_insert((0.0, 0.0));
            e.0 += p.size;
            if let Some(px) = self.resolved_position_price(*k, p.size, config) {
                e.1 += self.account.contract_value_of_key(k.symbol).signed_notional(p.size, px);
            }
        }
        out.into_iter().map(|(s, (q, n))| (s, q, n)).collect()
    }
}

/// `Engine::accepts_extra_symbol`'s probe: one lookup of `symbol`'s stored hash in `handles`. A function of no client
/// type, so it is compiled once, in this crate, with the set's probe in line. As a method of the generic `Engine<C>` it
/// was compiled in every binary that names a client, and a change elsewhere in one left the probe out of line there: a
/// call more per fill (F0 2026-12-13, `core_stepper`'s `folio-core` rows: +5.4 instructions a fill, from the bar lane's
/// series number in `vike-core`, which this code never runs).
/// The set is a map to `()` asked with `get`, not a `HashSet` asked with `contains`: as std builds hashbrown its `get`
/// is `#[inline]` and its `contains` and `contains_key` are not, so that probe was one more function of this crate,
/// in line here or not by the draw of the crate's codegen units (F0 2026-12-25, `folio-core 100000 10`: +2.36
/// instructions a step when a loop in `contingency.rs`, never run there, redrew them).
#[inline(never)]
fn extra_handles_hold(
    handles: &std::collections::HashMap<
        vike_marketdata::Symbol,
        (),
        std::hash::BuildHasherDefault<vike_marketdata::WordHash>,
    >,
    symbol: vike_marketdata::Symbol,
) -> bool {
    handles.get(&symbol).is_some()
}

/// `error` with its words read now ([`Engine::note_rejection`]'s table holds it for the node's life). Off the fold's
/// line: only a refusal that carries an error reaches it, on the core thread, once per refused order.
#[cold]
#[inline(never)]
fn keep_error(error: &vike_errors::ErrorCode) -> vike_errors::KeptError {
    vike_errors::KeptError::from(*error)
}

/// The mounted symbol `own`, for an order that names none (`Engine::symbol_denial`'s doc): a call on that rare branch
/// only, so the compiler lays it out of `Engine::early_denial`'s plain path wherever the generic engine is compiled.
/// Laid between its buy and sell paths, it cost every sell a jump (F0 2026-12-13, `tick-core 1000000 100`: +0.5
/// instructions an order, from a change in `vike-core` this code never runs).
#[cold]
#[inline(never)]
fn mounted_symbol(own: vike_marketdata::Symbol) -> vike_marketdata::Symbol {
    own
}
