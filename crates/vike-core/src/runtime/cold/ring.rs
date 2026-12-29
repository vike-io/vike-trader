//! COLD: the recent-events ring's writers, which no backtest path runs but a denial's list: a history core's ring
//! keeps no line (`recent_events_cap` 0), so its delivery log is dropped before `note_event`, and every `say*` /
//! `note_*` is a refusal's, a hold's or a watchdog's line (`note_denied` lists each `OrderDenied` on every core, a
//! backtest's too). On a LIVE core `note_event` runs on every event delivered, and carries no `#[cold]` for being
//! here. The role's contract and types: `crates/vike-core/src/runtime/journaling.rs`.
//!
//! **Every `OrderDenied` the core publishes is LISTED** on `CoreSnapshot::denied_orders`
//! (`note_denied`), the tradehub alert mount's only typed source for a
//! veto. Two sites call it: `crates/vike-core/src/runtime/cold/execution_report.rs`'s `publish_reported` (every
//! `publish_synthesized`, so the engine's gate through `publish_and_drive_outbox` and the combo's) and
//! `crates/vike-core/src/runtime/cold/broker_drain.rs`'s `deny_legs_as`, which publishes with a bare
//! `publish_to_numbered`. A new producer that publishes a denial with a bare `publish_to` or `publish_to_numbered` calls it too, or that veto never
//! alerts. `runtime/tests/denied_orders.rs` pins the list.
//!
//! **Every line the core writes about a LINKED GROUP has a typed twin** on `CoreSnapshot::group_notes`
//! (`note_group`, `vike_model::OrderGroupNote`): a bracket or an order list
//! REFUSED WHOLE (with the legs it names; none when it was refused before a leg id was taken, an account no engine runs,
//! an ambiguous venue or a list the book cannot build: `note_group_unminted`, `refusals/unroutable.rs`'s `unheld_account_refusal`
//! and `ambiguous_refusal` give the words, `NoteCoreOrder::ListRefused` a broken list's) and each leg HELD pending its entry's fill. It rides the observe wire, and a
//! reader (the one-shot CLI's outcome look) matches its fields, never the line. The note carries NO line: a refusal is
//! `vike_model::RefusalOrderGroup`, its catalog id and typed params, and a reader renders it from the catalog. A new line
//! about a bracket or an order list goes through `note_group`, never a bare `say_note`, or no reader sees it.

use crate::runtime::cold::journaling::{push_ring_line, push_twin, say_into};
use crate::runtime::journaling::{GROUP_NOTES_KEPT, RingNote};

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Whether this core keeps recent-events lines (`recent_events_cap > 0`; a history core keeps none): what a site on
    /// a per-fill or per-order path asks before it builds a note [`Self::say`] would drop.
    ///
    /// How often: once per note site reached (a refusal, a hold, a modify, a contingency, a watchdog's verdict);
    /// never per bar, order or fill of a usual run.
    #[inline]
    pub(crate) fn keeps_recent(&self) -> bool {
        self.hot.config.recent_events_cap > 0
    }

    /// The per-message twin of [`Self::say`]: push a DELIVERED event's rendered LINE onto the ring.
    ///
    /// ## Why this renders HERE, on the fold path (2026-07-29)
    ///
    /// #887 deferred rendering to publish, on the premise that "the ring is only ever READ at
    /// publish, which is coalesced to `snapshot_interval` (>= 16 ms), so rendering is pure waste on
    /// the fold thread". **That premise is false.** The runtime ALSO publishes whenever the core is
    /// about to go idle (`if self.hot.dirty`, immediately before `blocking_recv`), so a core whose
    /// events arrive sporadically publishes PER EVENT. Deferring therefore never avoided the
    /// format — it relocated it, and added a capture plus per-publish `Arc` traffic on top of it.
    ///
    /// MEASURED on the latency box (shielded cores, SCHED_FIFO 50, `--test-threads=1`, 8 interleaved reps):
    /// rendering here instead of at publish takes the baseline core-hop p99 from **2,024 ns to
    /// 802 ns**, and p50 from 321 ns to 296 ns. [`crate::runtime::cold::recent`] keeps the byte-identical
    /// rendering contract either way.
    ///
    /// A ring of `recent_events_cap == 0` keeps no line, so it renders none: the history stepper's
    /// (`crate::history`; measured 400 instructions a bar), never a live core's (64).
    ///
    /// EVERY line gets its typed twin ([`Self::note_twin`]): the event's shape with the figures its line shows, copied
    /// (`vike_execution::RecentLine::of`), its error's words kept, no text. The line is rendered FROM the twin
    /// (`vike_execution::RecentLine::write_to`), the one format a reader renders the twin with.
    ///
    /// How often: once per delivered event on a core whose ring is on (`note_delivered`: a live core), and once per
    /// cancel or modify refused for an order no engine holds (`refusals/unheld.rs`), where a history core returns at
    /// its first test; never per bar, order or fill of a backtest.
    pub(crate) fn note_event(&mut self, event: &Event) {
        if self.hot.config.recent_events_cap == 0 {
            return;
        }
        let twin = vike_execution::RecentLine::of(
            event,
            crate::runtime::cold::recent::error_of(event).as_ref(),
        );
        let mut line = String::new();
        twin.write_to(&mut line, self.hot.engine.registry.sessions());
        self.note_twin(twin);
        self.push_line(line.into());
    }

    /// **Keep the typed twin of one ring line** (`vike_execution::RecentNoteView`, the [`crate::runtime::cold::recent`] module doc),
    /// numbered after the newest, in a ring of the line ring's cap: a copy only, and no allocation once the ring is full
    /// (the oldest goes before the newest comes). Out of line: per delivered event, and the one writer of a `CoreCold`
    /// field on that path, so the fold never names it.
    ///
    /// How often: once per line a ring that keeps lines takes from an event (`note_event`, `note_lost`); never on a
    /// history core (its ring keeps no line).
    #[inline(never)]
    fn note_twin(&mut self, line: vike_execution::RecentLine) {
        push_twin(&mut self.cold.recent_notes, self.hot.config.recent_events_cap, line);
    }

    /// **Say one runtime note** (a watchdog's verdict, a restore's report, a book that moved): its ring line is the
    /// catalog id's `word` alone, no words, and its twin (`vike_execution::RecentLine::Runtime`) says it by `code`, its words kept by value, in the SAME twin ring and
    /// numbering as an order line's ([`Self::note_twin`]); a screen puts the words back from the catalog
    /// (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`). A ring that keeps no line (`recent_events_cap ==
    /// 0`, a history core) builds neither. Each family calls it through its own entry point, which hands its catalog
    /// value's `id().word()` and `error_code()` (`error_code()`, not `checked_error()`: the core renders no words; a
    /// test per variant proves it renders back).
    ///
    /// How often: once per runtime note (a watchdog's verdict, a restore's report, a refusal's or a hold's line);
    /// never per bar, order or fill of a usual run. A history core's ring keeps no line: `say_into` returns at its
    /// first test.
    #[cold]
    #[inline(never)]
    pub(crate) fn say(&mut self, word: &'static str, code: vike_errors::ErrorCode) {
        let cap = self.hot.config.recent_events_cap;
        say_into(&mut self.hot.recent, &mut self.cold.recent_notes, cap, word, code);
    }

    /// **Say one catalog value** ([`RingNote`]: an order verb's note, an order client id's or an account's refusal) on
    /// the ring through [`Self::say`]: its id word and its code, built only when the ring keeps a line.
    ///
    /// How often: once per order verb's, order client id's or account's catalog note said; never per bar, order or
    /// fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_note(&mut self, note: &impl RingNote) {
        if self.keeps_recent() {
            self.say(note.word(), note.code());
        }
    }

    /// [`Self::say`] of a risk watchdog's note (`notes/risk_notes.rs`'s [`NoteCoreRisk`]): its id word and its code,
    /// built only by a core that keeps the line (a history core interns no venue or symbol text for a note it drops).
    ///
    /// How often: once per risk watchdog's note said; never per bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_risk(&mut self, note: NoteCoreRisk) {
        if !self.keeps_recent() {
            return;
        }
        self.say(note.id().word(), note.error_code());
    }

    /// [`Self::say`] of a mount door's note (`mount_notes.rs`'s [`NoteCoreMount`]), built into a code only by a core
    /// that keeps the line.
    ///
    /// How often: once per mount door's note said; never per bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_mount(&mut self, note: NoteCoreMount) {
        if !self.keeps_recent() {
            return;
        }
        self.say(note.id().word(), note.error_code());
    }

    /// [`Self::say`] of an account change's note (`account_notes.rs`'s [`NoteCoreAccount`]), built into a code only by
    /// a core that keeps the line.
    ///
    /// How often: once per account change's note said; never per bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_account(&mut self, note: NoteCoreAccount) {
        if !self.keeps_recent() {
            return;
        }
        self.say(note.id().word(), note.error_code());
    }

    /// [`Self::say`] of a liveness watchdog's or a trading-state verb's note (`notes/liveness_notes.rs`'s
    /// [`NoteCoreLiveness`]), built into a code only by a core that keeps the line.
    ///
    /// How often: once per liveness watchdog's or trading-state verb's note said; never per bar, order or fill of a
    /// usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_liveness(&mut self, note: NoteCoreLiveness) {
        if !self.keeps_recent() {
            return;
        }
        self.say(note.id().word(), note.error_code());
    }

    /// [`Self::say`] of the order watchdog's note (`notes/watchdog_notes.rs`'s [`NoteCoreWatchdog`]), built into a
    /// code only by a core that keeps the line.
    ///
    /// How often: once per order watchdog's note said; never per bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_watchdog(&mut self, note: NoteCoreWatchdog) {
        if !self.keeps_recent() {
            return;
        }
        self.say(note.id().word(), note.error_code());
    }

    /// [`Self::say`] of an emulated order's note (`emulated_notes.rs`'s [`NoteCoreEmulated`]), built into a code only
    /// by a core that keeps the line.
    ///
    /// How often: once per emulated order's note said; never per bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_emulated(&mut self, note: NoteCoreEmulated) {
        if !self.keeps_recent() {
            return;
        }
        self.say(note.id().word(), note.error_code());
    }

    /// Ring one note held in a list before it could be said ([`PendingNote`]) through [`Self::say`].
    ///
    /// How often: once per note held before the core could say it: at boot, at a late join, at a restore.
    pub(crate) fn ring(&mut self, note: PendingNote) {
        let PendingNote::Said { word, code } = note;
        self.say(word, code);
    }

    /// [`Self::say`] of a reconcile pass's, an operator confirm's or the POSITION WITHOUT STOP net's note
    /// (`reconcile_notes.rs`): its code is built only on a core that keeps lines.
    ///
    /// How often: once per reconcile pass's, operator confirm's or POSITION WITHOUT STOP net's note said; never per
    /// bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_recon(&mut self, note: &NoteCoreRecon) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }

    /// [`Self::say`] of the HELD-FOR-RELEASE table's note (`held_notes.rs`), as [`Self::say_recon`].
    ///
    /// How often: once per HELD-FOR-RELEASE table's note said; never per bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_held_release(&mut self, note: &NoteCoreHeldRelease) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }

    /// [`Self::say`] of a core-held stop's note (`held_notes.rs`), as [`Self::say_recon`].
    ///
    /// How often: once per core-held stop's note said; never per bar, order or fill of a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn say_held_stop(&mut self, note: &NoteCoreHeldStop) {
        if self.keeps_recent() {
            self.say(note.id().word(), note.error_code());
        }
    }

    /// The twins `CoreSnapshot::recent_notes` publishes ([`Self::note_twin`]): the ring copied out once, with the
    /// order table their keys are said in, and kept for every publish until the next twin lands. Called by
    /// the publish only when a twin landed since the last copy, so a publish without one pays two refcounts.
    ///
    /// How often: once per publish after a twin landed (a live core's); a history core's ring takes no twin.
    #[inline(never)]
    pub(crate) fn copy_out_recent_notes(&mut self) {
        self.cold.recent_notes_published = Some(vike_execution::RecentNotes {
            sessions: self.hot.engine.registry.sessions().clone(),
            notes: self.cold.recent_notes.iter().cloned().collect(),
        });
    }

    /// The salvaged-from-a-mid-fold-panic twin of [`Self::note_event`] (audit C4): the event's line behind the
    /// `LOST(panic mid-fold) ` prefix, its twin `vike_execution::RecentLine::Lost`.
    ///
    /// How often: once per event a handler's panic left unfolded (`drain_poisoned`).
    #[cold]
    #[inline(never)]
    pub(crate) fn note_lost(&mut self, event: &Event) {
        if !self.keeps_recent() {
            return;
        }
        let twin = vike_execution::RecentLine::Lost(Box::new(vike_execution::RecentLine::of(
            event,
            crate::runtime::cold::recent::error_of(event).as_ref(),
        )));
        let mut line = String::new();
        twin.write_to(&mut line, self.hot.engine.registry.sessions());
        self.note_twin(twin);
        self.push_line(line.into());
    }

    /// The core's ring writer, [`push_ring_line`] on its ring and cap.
    ///
    /// How often: once per line a ring that keeps lines takes from an event (`note_event`, `note_lost`); never on a
    /// history core (its ring keeps no line).
    fn push_line(&mut self, line: std::sync::Arc<str>) {
        push_ring_line(&mut self.hot.recent, self.hot.config.recent_events_cap, line);
    }

    /// **List one denied order for `CoreSnapshot::denied_orders`**, the typed twin of its ring line: the newest
    /// [`vike_execution::DENIED_ORDERS_KEPT`], each with the venue and symbol of the order refused (`order`, the request in hand;
    /// else engine `engine_index`'s own) and a sequence a reader dedupes by. Called where every `OrderDenied` is
    /// published (`publish_reported`, `broker_drain.rs`'s `deny_legs_as`), never by a venue event.
    ///
    /// Per DENIAL, off the per-message fold: it rebuilds the shared list (one allocation, a refcount per kept entry)
    /// so a publish hands it on by one refcount. No log: the caller says the denial (the gate's lane, or the drain's).
    ///
    /// How often: once per `OrderDenied` the core publishes, in a backtest and live; never for an order admitted.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_denied(
        &mut self,
        engine_index: usize,
        denied: &vike_model::events::OrderDenied,
        order: Option<(vike_model::Venue, vike_marketdata::Symbol)>,
    ) {
        let engine = self.engine(engine_index);
        let listed = self.cold.denied_orders.as_deref().unwrap_or_default();
        let (venue, symbol) = match order {
            Some((venue, symbol)) if !symbol.as_str().is_empty() => (venue, symbol),
            Some((venue, _)) => (venue, vike_marketdata::Symbol::new(&engine.symbol)),
            None => (engine.venue, vike_marketdata::Symbol::new(&engine.symbol)),
        };
        let view = vike_execution::OrderDeniedView {
            sequence: listed.last().map_or(1, |d| d.sequence + 1),
            venue,
            symbol,
            account: engine.route_key,
            event: denied.clone(),
        };
        let kept = listed.len().saturating_sub(vike_execution::DENIED_ORDERS_KEPT - 1);
        let next = listed[kept..].iter().cloned().chain(std::iter::once(std::sync::Arc::new(view)));
        self.cold.denied_orders = Some(next.collect());
    }

    /// **Say one verdict on a linked group** (a bracket, an order list): its ring `line` (a note, [`Self::say_note`]), and its typed twin for
    /// `CoreSnapshot::group_notes`, the newest [`GROUP_NOTES_KEPT`] numbered in order, so a reader decides on the
    /// fields and renders the note from the catalog, never from the line. A ring that keeps no line (`recent_events_cap == 0`, a history core) keeps no
    /// twin either. Per group command, off the per-message fold.
    ///
    /// How often: once per bracket or order list refused whole, and once per leg held pending its entry's fill on a
    /// core that keeps lines; never for a plain order.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_group(
        &mut self,
        line: &impl RingNote,
        group: vike_model::OrderGroupKind,
        verdict: vike_model::OrderGroupVerdict,
        venue: vike_model::Venue,
        legs: Vec<OrderClientId>,
    ) {
        if self.hot.config.recent_events_cap > 0 {
            let listed = self.cold.group_notes.as_deref().unwrap_or_default();
            let note = vike_model::OrderGroupNote {
                sequence: listed.last().map_or(1, |n| n.sequence + 1),
                group,
                verdict,
                venue,
                legs,
            };
            let kept = listed.len().saturating_sub(GROUP_NOTES_KEPT - 1);
            let next = listed[kept..].iter().cloned().chain(std::iter::once(note));
            self.cold.group_notes = Some(next.collect());
        }
        self.say_note(line);
    }

    /// [`Self::note_group`] for a linked group refused WHOLE before a leg id was minted (an account it names that no
    /// engine runs, an ambiguous venue): `line` is the refusal's note, `refusal` its group twin, and no leg is named.
    ///
    /// How often: once per bracket or order list refused whole before a leg id was minted.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_group_unminted(
        &mut self,
        line: &impl RingNote,
        group: vike_model::OrderGroupKind,
        venue: vike_model::Venue,
        refusal: vike_model::RefusalOrderGroup,
    ) {
        let verdict = vike_model::OrderGroupVerdict::RefusedWhole { refusal };
        self.note_group(line, group, verdict, venue, Vec::new());
    }
}
