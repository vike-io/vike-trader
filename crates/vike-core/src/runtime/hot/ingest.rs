//! HOT: venue-event ingest on the backtest path: the pump of the in-process paper books (`pump_client`), every order
//! and fill event they answer folded in place by its order's number (`fold_own_book_in_place`, `fold_book_in_place`,
//! `fold_born`), a quote's paper books (`quote_paper_books`), a moment's end (`moment_tail`) and a submit's outbox
//! (`publish_and_drive_outbox`). The role's contract and the types both sides read:
//! `crates/vike-core/src/runtime/ingest.rs`; the rare and live-only code:
//! `crates/vike-core/src/runtime/cold/ingest.rs`.

use crate::runtime::cold::ingest::lose_answers;
use crate::runtime::ingest::{Born, InFlight};

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Pump venue events the in-process client synthesized (paper/test clients — `PaperExecution
    /// Client`, `TestExecutionClient`); real venue clients return `None` here, their events arrive
    /// over the ingest channel and are journaled at [`dispatch`](Self::dispatch)'s write-ahead site.
    ///
    /// SINK-ENABLEMENT: a client-synthesized event bypasses the ingest lane, so it would never hit
    /// that write-ahead site — historically the reason a *paper* session's fill stream was absent
    /// from the journal (documented in `tests/replay_fence.rs`'s module doc: a synthesizing client
    /// emits Submitted/Accepted/Fill/Filled INSIDE the submit dispatch, which "never reach the
    /// journal — replay could not reproduce them"). We journal each polled event HERE as the SAME
    /// `Ingest::Event` record a real venue event rides, so a paper session's fills are durable (the
    /// live tearsheet reads them back via `Journal::read_all`) AND replay-reproducible. This
    /// runs on the cold bar-close / event-arm path — never the p99 event fold — and every hook is a
    /// single `Option::is_some` no-op when journaling is off, so the default path stays byte-identical.
    ///
    /// `#[inline]`: every closed bar's fill pass asks it, and most find no event. A client that says it holds none
    /// (`ExecutionClient::has_events`: the paper books answer exactly, every other client says it may) is not polled,
    /// and when no engine's client holds one the drain below is not called.
    ///
    /// A fill drained here was made at the STANDING QUOTE (`vike_model::FillMode::Tick`): the in-process book is the
    /// paper book, and outside its bar clock and its close pass (each drained by [`Self::pump_client_as`] with its own
    /// mode) it fills an order on a quote (`ExecutionClient::on_tick_quote_key`) or meets a new one at the quote that stands.
    ///
    /// How often: once per submit, modify, cancel and quote of a paper book in a backtest and live (most find no event:
    /// the test is first).
    #[inline]
    pub(crate) fn pump_client(&mut self) {
        self.pump_client_as(vike_model::FillMode::Tick);
    }

    /// [`Self::pump_client`] after a call that makes an in-process book fill in `mode`: its bar clock (P1 of a moment,
    /// `NextOpen`) or its close pass (P7, `Close`). The mode is the strategy's `Fill::mode`, which `FillEvent` (a
    /// journal and wire type) does not carry: it is written on each fill the drain folds, never per bar.
    ///
    /// How often: once per call that makes an in-process book fill: every bar's open (P1) and close pass (P7), every
    /// order.
    #[inline]
    pub(crate) fn pump_client_as(&mut self, mode: vike_model::FillMode) {
        if !self.hot.engine.client.has_events()
            && self.hot.extra_engines.iter().all(|(_, e)| !e.client.has_events())
        {
            return;
        }
        self.pump_client_events(mode);
    }

    /// [`Self::pump_client`]'s drain, for a core where some client may hold an event: the plain drain, or the lent
    /// buffer's ([`Self::pump_client_events_lent`]) inside a lowering. Each fill one event folds is stated in `mode`
    /// (`AppliedFill::mode`).
    /// Only the test and two tail calls, both out of line (callgrind 2026-12-23): with the plain drain inlined here the
    /// lent path paid its frame, tick-core +33 instr an order (every paper order is pumped inside its lowering); with
    /// the test in the inlined [`Self::pump_client_as`] instead, `quote_paper_books` +2 a quote (tick-core-msg-streams).
    ///
    /// How often: once per pump whose test found a client holding an event: every paper order and fill of a backtest.
    #[inline(never)]
    fn pump_client_events(&mut self, mode: vike_model::FillMode) {
        if self.hot.lowered.is_some() {
            self.pump_client_events_lent(mode);
        } else {
            self.pump_client_events_plain(mode);
        }
    }

    /// [`Self::pump_client_events`] outside a lowering: the drain alone.
    ///
    /// How often: once per such pump outside a lowering.
    #[inline(never)]
    fn pump_client_events_plain(&mut self, mode: vike_model::FillMode) {
        self.drain_client_events(mode);
    }

    /// [`Self::pump_client_events`]' drain of every client's polled events, the body of both its paths
    /// ([`Self::pump_client_events_plain`], [`Self::pump_client_events_lent`]).
    /// `inline(always)`: no frame of its own under the pump's, F0 2026-12-22 (the lent path split off) xv-core -1.2
    /// instr/step, core -0.26/bar.
    ///
    /// How often: once per pump whose test found a client holding an event (both its paths).
    #[inline(always)]
    pub(in crate::runtime) fn drain_client_events(&mut self, mode: vike_model::FillMode) {
        // These synthesized events are a CONSEQUENCE of the message dispatch that reached `pump_client`, so they are
        // stamped on its clock ("one now per message", as `dispatch`'s), each at its OWN engine's form of it
        // (`CoreThread::core_clock_of`), read where a stamp is taken: never the primary's `now_ms`, which a fire or an
        // `on_fill` lowered on it moved to the bar's open (the T2 round-4 re-review's m1).
        while let Some(polled) = self.next_polled(0) {
            let from = self.hot.engine.applied_fills.len();
            self.pump_polled(polled);
            made_in(&mut self.hot.engine.applied_fills, from, mode);
        }
        for i in 0..self.hot.extra_engines.len() {
            while let Some(polled) = self.next_polled(i + 1) {
                let from = self.hot.extra_engines[i].1.applied_fills.len();
                self.pump_polled_extra(i, polled);
                made_in(&mut self.hot.extra_engines[i].1.applied_fills, from, mode);
            }
        }
    }

    /// One event the primary engine's client handed [`Self::pump_client_events`], folded.
    ///
    /// How often: once per event the primary's client hands a pump: every order and fill event of a backtest.
    pub(in crate::runtime) fn pump_polled(&mut self, polled: vike_execution::Polled) {
        let Some((event, order)) = self.polled_event(0, polled) else { return };
        // Nothing to journal, nothing to report, a bus that would fold it at once and drop it (a history core): the
        // event is folded where the book handed it over, by its order's number.
        if self.folds_own_books_in_place() {
            self.fold_own_book_in_place(0, event, order);
            return;
        }
        self.pump_published(0, event, order);
    }

    /// One event extra engine `i`'s client handed [`Self::pump_client_events`], folded.
    ///
    /// How often: once per event an extra engine's client hands a pump: every order and fill event of a cross-venue
    /// backtest's other engine.
    fn pump_polled_extra(&mut self, i: usize, polled: vike_execution::Polled) {
        let Some((event, order)) = self.polled_event(i + 1, polled) else { return };
        if self.folds_own_books_in_place() {
            self.fold_own_book_in_place(i + 1, event, order);
            return;
        }
        self.pump_published(i + 1, event, order);
    }

    /// Whether [`Self::pump_client`]'s hooks around a fold are all inert: no journal (`journal_pumped_event`,
    /// `maybe_cadence_snap`), no execution report (`kept_for_report`), and a bus that would fold the event at once and
    /// drop it (`EventBus::folds_in_place`). A history core.
    ///
    /// How often: once per polled event and per drained submit (`pump_polled`, `polled_event`, `answers_by_return`).
    #[inline]
    pub(in crate::runtime) fn folds_own_books_in_place(&self) -> bool {
        self.rare & (RARE_JOURNAL | RARE_EXECUTION_REPORTS) == 0 && self.hot.bus.folds_in_place()
    }

    /// **Whether engine `index`'s book may answer a submit by return** (plan D's C2, decision 0310's amendment of
    /// 2026-12-05: `vike_execution::ExecutionClient::submit_born`, folded by [`Self::fold_born`]): a history core (the
    /// engine frees its finished orders, which only `CoreStepper::new` sets, and [`Self::folds_own_books_in_place`])
    /// with no answer waiting anywhere (no wrap the pump took, no client holding an event). Then the
    /// [`Self::pump_client`] right after the submit would fold the book's `Submitted` and `Accepted` first, so folding
    /// them just before it folds the same steps in the same order. A live engine frees nothing: one load and compare.
    ///
    /// How often: once per drained submit of a backtest and live (`lower_submit_as`).
    #[inline]
    pub(crate) fn answers_by_return(&self, index: usize) -> bool {
        #[cfg(test)]
        if self.cold.answers_by_queue {
            return false;
        }
        self.engine(index).registry.frees_finished()
            && self.folds_own_books_in_place()
            && self.hot.pumped_wrap.is_none()
            && !self.hot.engine.client.has_events()
            && self.hot.extra_engines.iter().all(|(_, e)| !e.client.has_events())
    }

    /// **One own-book event of engine `index`, folded where its book handed it over** ([`Self::pump_client`] when
    /// [`Self::folds_own_books_in_place`]): the same calls around the same fold, in the same order (the contingency
    /// classified before it and driven after it, the own-book bracket), by the number of the order it names
    /// (`vike_execution::Engine::fold_numbered`, `ExecutionClient::poll_numbered`), and dropped there: no copy into a
    /// log that drops it, no lookup of a name the book already numbered. An `OrderCancelRejected` takes the bus, which
    /// keeps it for the core's record of the cancel (`drain_delivered`). A fold that panics leaves the event on the
    /// bus's poisoned list, as a publish's drain guard does.
    ///
    /// How often: once per own-book event a history core folds in place: an order or fill event of a backtest.
    fn fold_own_book_in_place(
        &mut self,
        index: usize,
        event: Event,
        order: Option<vike_execution::OrderCoreId>,
    ) {
        let drive = self.contingency_terminal(index, order, &event);
        let engine = match index {
            0 => &mut self.hot.engine,
            i => &mut self.hot.extra_engines[i - 1].1,
        };
        engine.fold_own_book(true);
        if matches!(event, Event::OrderCancelRejected(_)) {
            self.hot.bus.publish(event, engine);
        } else {
            let mut event = Some(event);
            let folding = InFlight { bus: &mut self.hot.bus, event: &mut event };
            if let Some(event) = &folding.event {
                engine.fold_numbered(event, order);
            }
            // folded: dropped where the guard holds it, which then finds nothing to keep
            *folding.event = None;
        }
        engine.fold_own_book(false);
        if let Some((leg, d)) = drive {
            self.drive_contingency(leg, d, self.core_clock_of(index));
        }
    }

    /// **What engine `index`'s client handed the pump, as an event** ([`Self::pump_client`]): an event as it came, and a
    /// paper book's typed answer (`vike_execution::BookEvent`, decision 0310) folded typed where the event would fold in
    /// place ([`Self::fold_book_in_place`], `None` then), else written as the `Event` the book would have written
    /// (`vike_execution::Engine::book_event_as_events`: a fill's two, its wrap taken next, `CoreHot::pumped_wrap`) for
    /// the journal, the report and the bus. An answer whose order
    /// the engine does not hold folds typed, which drops and counts it as the event's fold would.
    ///
    /// How often: once per answer a client hands a pump (`pump_polled`, `pump_polled_extra`).
    #[inline]
    fn polled_event(
        &mut self,
        index: usize,
        polled: vike_execution::Polled,
    ) -> Option<(Event, Option<vike_execution::OrderCoreId>)> {
        match polled {
            vike_execution::Polled::Event(event, order) => Some((event, order)),
            vike_execution::Polled::Book(answer) => {
                let events = (!self.folds_own_books_in_place())
                    .then(|| self.engine(index).book_event_as_events(&answer))
                    .flatten();
                match events {
                    Some((event, wrap)) => {
                        // a fill's wrap is its next event: the pump takes it before it polls again
                        self.hot.pumped_wrap =
                            wrap.map(|wrap| Box::new((wrap, Some(answer.order))));
                        Some((event, Some(answer.order)))
                    }
                    None => {
                        // the fold's one fork, asked once: only a fill is classified, and only while the
                        // contingency book holds a leg (the bit first: a plain core reads nothing else)
                        if self.rare & RARE_CONTINGENCY == 0
                            || !matches!(answer.kind, vike_execution::BookEventKind::Fill(_))
                        {
                            self.fold_book_in_place::<true, false>(index, answer);
                        } else {
                            self.fold_book_in_place::<false, false>(index, answer);
                        }
                        None
                    }
                }
            }
        }
    }

    /// The next answer engine `index`'s client hands the pump: a typed fill's wrap the pump wrote as events
    /// ([`Self::polled_event`], `CoreHot::pumped_wrap`), else the client's next.
    ///
    /// How often: once per answer a pump drains, and once more where it finds none.
    #[inline]
    pub(in crate::runtime) fn next_polled(
        &mut self,
        index: usize,
    ) -> Option<vike_execution::Polled> {
        if let Some(wrap) = self.hot.pumped_wrap.take() {
            let (event, order) = *wrap;
            return Some(vike_execution::Polled::Event(event, order));
        }
        match index {
            0 => self.hot.engine.client.poll_numbered(),
            i => self.hot.extra_engines[i - 1].1.client.poll_numbered(),
        }
    }

    /// **One typed answer of engine `index`'s book, folded where the book handed it over** ([`Self::polled_event`]):
    /// the own-book bracket around `vike_execution::Engine::fold_book`, as [`Self::fold_own_book_in_place`] folds its
    /// events. A fill is classified for the contingency book before it folds and drives it after, as its wrap's event is
    /// ([`Self::contingency_fill`]); no other typed answer ends an order. A fold that panics leaves the answer on
    /// [`CoreCold::lost_book_answers`], which the panic's drain says as it says a lost event.
    ///
    /// ONE body, its two forks decided where it is called. `PLAIN`: the caller read [`RARE_CONTINGENCY`] clear, or the
    /// answer is no fill, so nothing is classified and nothing is carried across the fold for the book. Not `PLAIN`: a
    /// fill while the book holds a leg, the only answer that drives it. `SCOPED`: the primary inside its fill scope
    /// ([`Self::pump_client_scoped`], `index` 0), folded by `vike_execution::Engine::fold_book_scoped`.
    ///
    /// How often: every typed answer of a paper book that folds in place, a fill of a history run among them.
    pub(in crate::runtime) fn fold_book_in_place<const PLAIN: bool, const SCOPED: bool>(
        &mut self,
        index: usize,
        answer: vike_execution::BookEvent,
    ) {
        debug_assert_eq!(
            PLAIN,
            self.rare & RARE_CONTINGENCY == 0
                || !matches!(answer.kind, vike_execution::BookEventKind::Fill(_)),
            "the plain fold is every answer's but a fill's while the contingency book holds a leg"
        );
        debug_assert!(!SCOPED || index == 0, "a fill scope is the primary's");
        let index = if SCOPED { 0 } else { index };
        let drive = match answer.kind {
            vike_execution::BookEventKind::Fill(f) if !PLAIN => {
                // Straight to the cold classifier, past the bit's test its caller made. KEEP it so: this closure goes out
                // of line with it, and the pump's own frame then saves two registers fewer for EVERY typed answer.
                // Through `Self::contingency_fill` the closure is inlined: a fill here falls 26 instr and every other
                // typed answer rises 6 or 7 (F0 2026-12-25: core +0.36, sampled market +0.70, xv-core +1.74, sampled
                // group -0.22 instr a bar or step).
                self.engine(index).order_key(answer.order).and_then(|key| {
                    let (q, px) = (f.last_qty, f.last_price);
                    self.contingency_fill_held(index, Some(answer.order), &key, q, px, f.full)
                })
            }
            vike_execution::BookEventKind::Fill(_)
            | vike_execution::BookEventKind::Submitted
            | vike_execution::BookEventKind::Accepted => None,
        };
        let engine = match index {
            0 => &mut self.hot.engine,
            i => &mut self.hot.extra_engines[i - 1].1,
        };
        engine.fold_own_book(true);
        let mut folding = AnswerInFlight { cold: &mut self.cold, index, answer: Some(answer) };
        #[cfg(test)]
        panic_if_asked(&mut folding.cold.panic_folding, &answer);
        #[cfg(test)]
        note_book_fold(PLAIN, SCOPED);
        if SCOPED {
            engine.fold_book_scoped(answer);
        } else {
            engine.fold_book(answer);
        }
        folding.answer = None;
        drop(folding);
        engine.fold_own_book(false);
        if let Some((leg, d)) = drive {
            self.drive_contingency(leg, d, self.core_clock_of(index));
        }
    }

    /// **A born order's answers, folded where the pump would have folded them** (plan D's C2,
    /// `vike_execution::ExecutionClient::submit_born`): called right before the [`Self::pump_client`] after the submit,
    /// whose first answers they would have been ([`Self::answers_by_return`]), through the same fold as
    /// [`Self::fold_book_in_place`] (no contingency: neither step ends an order; no own-book bracket: only a fill's trade
    /// id reads it). A fold that panics leaves the answer it was folding on [`CoreCold::lost_book_answers`], as the
    /// pump's does, and the `Accepted` after a `Submitted` that panicked beside it: the core holds it as it holds a
    /// pumped wrap, which the panic's drain says lost too. Each step is folded by its own call, its kind written there:
    /// no answer is moved whole through an iterator.
    /// `inline(always)`: one caller (`lower_submit`), once an order: its frame and spills go, F0 core full -0.46
    /// instr/bar, folio-core 10 -6.60/step.
    ///
    /// How often: once per drained submit a history core's book answered by return.
    #[inline(always)]
    pub(crate) fn fold_born(&mut self, index: usize, born: Born) {
        let engine = match index {
            0 => &mut self.hot.engine,
            i => &mut self.hot.extra_engines[i - 1].1,
        };
        let mut folding = BornInFlight { cold: &mut self.cold, index, born: Some(born), folded: 0 };
        let answer = |kind| vike_execution::BookEvent { order: born.order, at: born.at, kind };
        // the order found once for both steps: neither moves it
        let at = engine.registry.position_of(born.order);
        #[cfg(test)]
        panic_if_asked(
            &mut folding.cold.panic_folding,
            &answer(vike_execution::BookEventKind::Submitted),
        );
        engine.fold_book_at(at, answer(vike_execution::BookEventKind::Submitted));
        folding.folded = 1;
        if born.last == vike_model::LifecycleStep::Accepted {
            #[cfg(test)]
            panic_if_asked(
                &mut folding.cold.panic_folding,
                &answer(vike_execution::BookEventKind::Accepted),
            );
            engine.fold_book_at(at, answer(vike_execution::BookEventKind::Accepted));
        }
        folding.born = None;
    }

    /// **A quote is the clock of the paper books it reaches** (decision 0285's amendment of 2026-11-16): every
    /// running engine of `venue` that states the `paper` tier and holds `symbol` hands the quote to its book
    /// (`ExecutionClient::on_tick_quote_key`), which fills a resting order the moment the quote reaches it, at the side
    /// that reached it; the fills fold, then a strategy's stop resting on a paper engine is judged on the same
    /// quote (`fire_paper_conditionals`, by the caller: `fold_quote`'s one test of the word, [`RARE_TICK_KINDS`], right
    /// after this), so the market order it releases fills at it too. The `Ingest::Quote`
    /// arm calls this only while [`CoreHot::any_paper_engine`], so the fold of a node with no paper engine pays one bool
    /// per quote and nothing else. The engines are the pair's tick row's (`runtime/tick_rows.rs`'s `TickRow::paper`,
    /// planned: the venue's running engines STATED paper that take the symbol, in engine order), each book handed the
    /// symbol's handle (`ExecutionClient::on_tick_quote_key`): nothing compared as text per quote.
    ///
    /// **On a core of several engines, only the books the quote reached are asked for events** ([`Self::pump_row_books`]).
    /// A client's event is pumped by the call that queued it (every submit, modify, cancel, bar clock and close pass
    /// ends in a pump), and a pump drains every engine's client, each fold it makes touching its own engine's client
    /// alone (a contingency group's legs are on one account, decision 0254), so before this quote no client holds one.
    /// When none of the row's books made an event, the whole pump (`pump_client`, which asks every engine's client)
    /// would find nothing and is not called, and the deliveries (`dispatch_applied_fills`) are called only when there is
    /// something to deliver or prune ([`Self::deliveries_owed`]), what that call would find. A debug build checks that
    /// no paper book outside the row holds an event when the pump is skipped.
    ///
    /// How often: once per quote `fold_quote` folds while a paper engine runs: a tick backtest's and a paper node's.
    #[inline(never)]
    pub(crate) fn quote_paper_books(&mut self, row: usize, bid: f64, ask: f64, ts: i64) {
        let symbol = self.hot.tick_rows[row].symbol;
        let mut k = 0;
        while let Some(&engine_index) = self.hot.tick_rows[row].paper.get(k) {
            k += 1;
            self.engine_mut(engine_index).client.on_tick_quote_key(symbol, bid, ask, ts);
        }
        if k > 0 {
            // one engine: the whole pump asks the row's one book, and the deliveries' own test is the owed one
            let one = self.hot.extra_engines.is_empty();
            #[cfg(test)]
            let one = one || self.cold.quote_pump_whole;
            if one {
                self.pump_client();
                self.dispatch_applied_fills();
            } else {
                self.pump_row_books(row);
            }
        }
    }

    /// [`Self::quote_paper_books`]' pump on a core of several engines: the row's books asked for events, the whole pump
    /// (`pump_client`) only when one holds one, and the deliveries only when owed ([`Self::deliveries_owed`]). Out of
    /// line: a core of one engine takes the whole pump, which asks its one book and nothing else.
    ///
    /// How often: once per such quote on a core of several engines (a cross-venue tick backtest).
    #[inline(never)]
    fn pump_row_books(&mut self, row: usize) {
        let mut events = false;
        let mut k = 0;
        while let Some(&engine_index) = self.hot.tick_rows[row].paper.get(k) {
            k += 1;
            events |= self.engine(engine_index).client.has_events();
        }
        if events {
            self.pump_client();
        } else {
            #[cfg(debug_assertions)]
            self.debug_check_no_book_event();
        }
        if events || self.deliveries_owed() {
            self.dispatch_applied_fills();
        }
    }

    /// End `mount_slot`'s bar step: the hold [`Self::hold_paper_close`] opened for it is released, and the bar
    /// orders the step filed wait in [`CoreCold::closes_held`] for the moment's close fills (P7,
    /// [`Self::fill_held_closes`]), after every step of the moment (they rest in the book meanwhile, and nothing
    /// reaches it before P7: no quote and no bar folds inside a moment); then the slot's step, when the step marked one
    /// ([`Self::open_step_tail`]). Every bar step asks it: the ask is one `bool` read inline, the rest out of line
    /// (cold: once per such step).
    ///
    /// How often: once per bar step of a mount, in a backtest and live; its work only behind `RARE_STEP_TAIL`.
    #[inline]
    pub(crate) fn end_paper_hold(&mut self, mount_slot: usize) {
        if self.rare & RARE_STEP_TAIL != 0 {
            self.end_step_tail(mount_slot);
        }
    }

    /// **The end of a moment**, after every step of it (P6): P7, the close fills ([`Self::fill_held_closes`]). One
    /// `bool` read while no `fill = "close"` mount runs.
    ///
    /// How often: once per moment and per one-series bar, at its end; one bit read while no close is held.
    #[inline]
    pub(crate) fn moment_tail(&mut self, members: &[super::MomentBar<'_>]) {
        if self.rare & RARE_MOMENT_TAIL != 0 {
            self.moment_tail_now(members);
        }
    }

    /// Classify a folded event for the live-runtime OTO/OCO/OUO drive: a FULL fill (arm held children,
    /// cancel OCO siblings, reduce OUO ones), a PARTIAL fill of an `Ouo` leg (reduce its siblings by
    /// that fill: ruling 3 of wave 4, the per-fill quantity; a partial fill of any other leg leaves the
    /// group resting, as it always did), a TERMINAL (`Ended`: clean the dead leg), `None` for everything
    /// else. A terminal is `Ended` whatever the order filled; the drive reads what it filled after the fold
    /// (`drive_contingency_on_terminal`): a parent that filled some arms its held OTO children for their
    /// share of it (its fills are over, and what it filled is its full fill: decision 0264), one that filled
    /// nothing cascade-drops them. The lookup runs only for a leg of the book. Gated on a
    /// non-empty book so the no-bracket path is a single read of [`RARE_CONTINGENCY`]. Shared by `pump_client`
    /// (client-synthesized events), the `Ingest::Event` arm (real venue events), AND the synchronous
    /// submit outboxes (`publish_and_drive_outbox`) — the ONE classifier every fold site consults so
    /// they cannot drift. `OrderDenied` (a RiskGate veto / Halted, emitted SYNCHRONOUSLY by
    /// `submit_order`) is a terminal-without-fill here: a denied bracket entry must cascade-drop its
    /// held children, never orphan them.
    ///
    /// The leg is named by its NUMBER (the book keys it so, plan D's N4′): `order` when the event came with it (an
    /// in-process book's), else engine `engine`'s order of the event's name, found once here. An order the core never
    /// numbered is no leg.
    ///
    /// How often: once per order event a fold classifies (pumped, published, a submit's outbox), in a backtest and
    /// live; one bit read while the contingency book is empty.
    pub(crate) fn contingency_terminal(
        &self,
        engine: usize,
        order: Option<OrderCoreId>,
        event: &Event,
    ) -> Option<(OrderCoreId, ContingencyDrive)> {
        if self.rare & RARE_CONTINGENCY == 0 {
            return None;
        }
        self.contingency_terminal_held(engine, order, event)
    }

    /// Publish a SYNCHRONOUS submit outbox to engine `index` and drive the contingency book for any
    /// terminal in it — the submit-site twin of the `Ingest::Event`/`pump_client` drive. A synchronous
    /// `submit_order`/`submit_order_batch` can emit `OrderDenied` (RiskGate veto / Halted) or a
    /// capability `OrderRejected` right here, drained by a bare `publish_to`; without driving it, a
    /// DENIED bracket entry would leave its held OTO children orphaned forever (never armed, never
    /// removed, re-Snapped every checkpoint). Publish FIRST (the engine folds the terminal), THEN
    /// drive — the same order the other two fold sites use. Byte-identical no-bracket path (the
    /// classifier early-returns on an empty book).
    ///
    /// ⚠ DELIBERATELY NOT GATED ON THE FOLD VERDICT, unlike the `Ingest::Event` venue lane. This is
    /// not an oversight to be tidied up: `gate_and_register` publishes `OrderDenied` for an order it
    /// deliberately never REGISTERED, so that event folds `EventBusFold::Dropped` BY DESIGN (it lands on
    /// `on_event`'s unknown-order-client-id branch and even moves `events_dropped_order_unknown`). Gating here would
    /// therefore suppress exactly the cascade-drop this function exists to perform, orphaning a
    /// denied bracket entry's held children forever. These events are engine-synthesized and
    /// unreachable by a venue — `Event` is never deserialized from a venue payload — so the hostile
    /// -venue argument that gates the other lane does not apply.
    ///
    /// `submitted` are the requests the submit handed the engine: each one the engine REGISTERED is reported at
    /// its registration, before the outbox folds, and a deny in the outbox is reported from its request, which
    /// the engine never registered (`execution_report.rs`).
    ///
    /// How often: once per submit or modify whose synchronous outbox holds an event: in a backtest an order list, a
    /// modify, an emulated arm, an order its book does not answer by return; live, every submit.
    pub(crate) fn publish_and_drive_outbox(
        &mut self,
        index: usize,
        mut outbox: EventBusOutbox,
        now: i64,
        submitted: &[OrderRequest],
    ) {
        loop {
            // lent as the numbered drive lends it: no move into `publish_synthesized`'s slot
            let mut slot = outbox.0.pop_front();
            let Some(event) = &slot else { break };
            let drive = self.contingency_terminal(index, None, event);
            // a deny's request names its venue and symbol for `note_denied`, journaling or not
            let request = if self.rare & RARE_EXECUTION_REPORTS != 0
                || matches!(event, Event::OrderDenied(_))
            {
                event
                    .order_client_id()
                    .and_then(|id| submitted.iter().find(|r| r.order_client_id == *id))
            } else {
                None
            };
            // `publish_synthesized` with no number: the same `publish_reported(.., None, None)`
            self.publish_synthesized_numbered(index, &mut slot, request, None);
            if let Some((leg, d)) = drive {
                self.drive_contingency(leg, d, now);
            }
        }
    }

    /// [`Self::publish_and_drive_outbox`] of the outbox of ONE order the core numbered `order` (its submit's or its
    /// modify's: every event in it names that order): each event folds by the number
    /// ([`Self::publish_to_numbered`]), and a deny's request is the one `submitted` holds, so no name is asked or
    /// compared (plan D's N2); its contingency leg is found by the number too. `None` is
    /// [`Self::publish_and_drive_outbox`], which keeps its own body: every submit calls it, and delegating here cost
    /// each order instructions and moved the bench's codegen (F0).
    ///
    /// How often: once per numbered submit or modify whose outbox holds an event (`submit_tail`, `modify_by_number`).
    pub(crate) fn publish_and_drive_outbox_numbered(
        &mut self,
        index: usize,
        mut outbox: EventBusOutbox,
        now: i64,
        submitted: &[OrderRequest],
        order: Option<vike_execution::OrderCoreId>,
    ) {
        loop {
            // popped into the slot it is lent from: a fresh slot each round, so no pop is moved into it
            let mut slot = outbox.0.pop_front();
            let Some(event) = &slot else { break };
            let drive = self.contingency_terminal(index, order, event);
            // a deny's request names its venue and symbol for `note_denied`, journaling or not
            let request = if self.rare & RARE_EXECUTION_REPORTS != 0
                || matches!(event, Event::OrderDenied(_))
            {
                match (order, submitted) {
                    (Some(_), [one]) => {
                        debug_assert_eq!(
                            event.order_client_id(),
                            Some(&one.order_client_id),
                            "a numbered order's outbox names that order"
                        );
                        Some(one)
                    }
                    _ => event
                        .order_client_id()
                        .and_then(|id| submitted.iter().find(|r| r.order_client_id == *id)),
                }
            } else {
                None
            };
            self.publish_synthesized_numbered(index, &mut slot, request, order);
            if let Some((leg, d)) = drive {
                self.drive_contingency(leg, d, now);
            }
        }
    }
}

/// A typed answer being folded ([`CoreThread::fold_book_in_place`]): a fold that panics leaves it on the core's list
/// of lost answers (`CoreCold::lost_book_answers`, through [`lose_answers`]), engine `index`'s, as [`InFlight`] leaves
/// its event on the bus's poisoned list. It holds the place of `CoreThread::cold`, an address: a fold that did not panic
/// loads nothing cold.
struct AnswerInFlight<'a, C: ExecutionClient> {
    cold: &'a mut Box<CoreCold<C>>,
    index: usize,
    answer: Option<vike_execution::BookEvent>,
}

impl<C: ExecutionClient> Drop for AnswerInFlight<'_, C> {
    /// How often: once per typed answer folded in place (`fold_book_in_place`), a panic's unwind included.
    fn drop(&mut self) {
        if let Some(answer) = self.answer.take() {
            lose_answers(self.cold, self.index, std::iter::once(answer));
        }
    }
}

/// A test's panic in the fold of `answer`, when `hook` (`CoreCold::panic_folding`) asks one of its step: taken by it.
///
/// How often: test builds only, once per typed answer and per born answer folded.
#[cfg(test)]
fn panic_if_asked(
    hook: &mut Option<vike_model::LifecycleStep>,
    answer: &vike_execution::BookEvent,
) {
    if hook.take_if(|step| *step == answer.kind.step()).is_some() {
        panic!("a test's panic folding {answer:?}");
    }
}

#[cfg(test)]
thread_local! {
    /// How many typed answers this thread's cores folded in place, by copy of [`CoreThread::fold_book_in_place`]:
    /// `[PLAIN][SCOPED]`. A test's proof of which copies its session drove, as `vike_execution::births_on_this_thread`
    /// is of which verbs are born.
    pub(in crate::runtime) static BOOK_FOLDS: std::cell::Cell<[[u64; 2]; 2]> =
        const { std::cell::Cell::new([[0; 2]; 2]) };
}

/// One more typed answer folded by the `plain`, `scoped` copy on this thread ([`BOOK_FOLDS`]).
///
/// How often: test builds only, once per typed answer folded in place.
#[cfg(test)]
fn note_book_fold(plain: bool, scoped: bool) {
    BOOK_FOLDS.with(|folds| {
        let mut by_copy = folds.get();
        by_copy[usize::from(plain)][usize::from(scoped)] += 1;
        folds.set(by_copy);
    });
}

/// A born order's answers being folded ([`CoreThread::fold_born`]), `folded` of them done: a fold that panics leaves
/// the rest, the one it was folding first, on the core's list of lost answers, as [`AnswerInFlight`] leaves its one.
struct BornInFlight<'a, C: ExecutionClient> {
    cold: &'a mut Box<CoreCold<C>>,
    index: usize,
    born: Option<Born>,
    folded: usize,
}

impl<C: ExecutionClient> Drop for BornInFlight<'_, C> {
    /// How often: once per born submit folded (`fold_born`), a panic's unwind included.
    fn drop(&mut self) {
        if let Some(born) = self.born.take() {
            lose_answers(self.cold, self.index, born.answers().skip(self.folded));
        }
    }
}

/// The fills one in-process event folded (`fills` past `from`), stated in `mode`
/// ([`CoreThread::pump_client_as`]): the fold writes `Venue`, the drain knows the call that made them.
///
/// How often: once per polled event a pump drains.
pub(in crate::runtime) fn made_in(
    fills: &mut [vike_execution::execution_engine::AppliedFill],
    from: usize,
    mode: vike_model::FillMode,
) {
    for fill in fills.iter_mut().skip(from) {
        fill.mode = mode;
    }
}
