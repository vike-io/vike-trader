//! COLD: the write-ahead journal, which no backtest path runs: a history core writes no journal, and folds its own
//! book's events in place, so the pump's `journal_pumped_event` is a live core's too. The role's contract and types:
//! `crates/vike-core/src/runtime/journaling.rs`.

use crate::runtime::journaling::JournalFenceHalt;
use vike_journal::JournalPositionUnknownCause;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// The wait every engine runs before an order effect leaves the process (decision 0279) (`vike_execution::Engine::fence_send`) — it returns once every
    /// journal record appended so far (a lazy tail of execution reports excepted, `vike_journal`'s handoff) is in
    /// the segment file's page cache — or `None` without a
    /// journal. Installed on every engine at assembly and on every engine an account adds later. An answer of
    /// `vike_execution::JournalCannotWrite` raises [`CoreHot::journal_refused`] for the drain boundary.
    ///
    /// `None` on a REPLAY core (`CoreConfig::replay_core`) too: nothing it sends leaves the process (its client is
    /// `crates/vike-core/src/replay/client.rs`'s `ExecutionClientJournalReplay`) and its scratch journal is read only after it stopped
    /// (`crates/vike-core/src/replay/refold.rs`'s `run_replay_core`), so no send waits on it. A fence there would let
    /// a write thread more than the bound behind on a long boot refold refuse the replayed orders and HALT the state
    /// the boot applies.
    ///
    /// How often: once per engine at assembly, and once per engine an account adds later.
    pub(crate) fn journal_send_fence(&self) -> Option<vike_execution::OrderSendFence> {
        if self.hot.config.replay_core {
            return None;
        }
        let fence = self.cold.journal.as_ref()?.write_fence();
        let refused = Arc::clone(&self.hot.journal_refused);
        // a test's fence waits a stall out (`CoreConfig::journal_fence_waits_out_stalls`); no release build has it
        #[cfg(any(test, feature = "test-support"))]
        if self.hot.config.journal_fence_waits_out_stalls {
            return Some(vike_execution::OrderSendFence::new(move || {
                crate::testkit::waiting_out_stalls(|| fence.wait())
                    .inspect_err(|_| refused.store(true, Ordering::Relaxed))
            }));
        }
        Some(vike_execution::OrderSendFence::new(move || {
            fence.wait().inspect_err(|_| refused.store(true, Ordering::Relaxed))
        }))
    }

    /// **The node HALTS when its journal cannot write** (decision 0279's addendum of 2026-11-23): an engine's fence
    /// answered `vike_execution::JournalCannotWrite`, so every engine is `Halted` and the node floor with it (a halt
    /// still admits a covered exit, and a cancel is never gated), the fault is published (`trade health` fails its
    /// `core` check; the desktop and Telegram show it, and `CoreSnapshot::journal_fence_halt` raises a
    /// `journal_fence_halt` alert) and the transition is said at ERROR, once per halt, EVEN on a node every engine
    /// of which was halted already (then no state moves and no `Snapshot` is written, but the journal still cannot
    /// write). Nothing is cancelled: the resting book, its venue-held stops among it, keeps protecting the positions.
    /// A `Snapshot` of the halted engines follows, as after a panic (`journal_panic_halt`), so a refold starts from the
    /// refusals the live core made instead of sending what it refused; what each engine held BEFORE this halt is kept
    /// ([`JournalFenceHalt`]) for the exit `Snapshot` and a stall's lift. A STALL (no write failed) lifts by itself
    /// once the writer has caught up (`journal_stall.rs`'s `tick_journal_stall`, decision 0279's amendment of
    /// 2026-11-25); a failure holds until the restart.
    ///
    /// How often: once per drain boundary at which an engine's fence had refused (`CoreHot::journal_refused` raised);
    /// never on a history core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(crate) fn halt_for_unwritable_journal(&mut self) {
        self.hot.journal_refused.store(false, Ordering::Relaxed);
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            // A fence gave up again while the halt holds: the writer fell behind, so a stall's quiet starts over.
            fence.stall.fell_behind();
        } else {
            // A stall that lifts by itself, or a halt held until the restart (`journal_stall.rs`).
            let stall = self.journal_stall_at_halt();
            let fault = stall.fault();
            tracing::error!(target: "vike_core::core", "{fault}");
            let engines = (0..=self.hot.extra_engines.len()).map(|i| self.engine(i).trading_state);
            let halt = JournalFenceHalt {
                node: self.cold.node_floor,
                node_cause: None,
                engines: engines.collect(),
                at_exit: false,
                stall,
            };
            self.cold.journal_fence_halt.with(&mut self.rare, |h| *h = Some(halt));
            self.say_health(NoteCoreHealth::JournalHalt { fault: fault.clone() });
            if self.cold.fault.is_none() {
                self.cold
                    .fault
                    .with(&mut self.rare, |f| *f = Some(super::core_thread::Fault::of(fault)));
            }
            self.hot.dirty = true;
        }
        let halted = |e: &Engine<C>| e.trading_state == TradingState::Halted;
        if self.cold.node_floor == TradingState::Halted
            && halted(&self.hot.engine)
            && self.hot.extra_engines.iter().all(|(_, e)| halted(e))
        {
            // No state moves, and the cause does: every engine reads `JournalFence` (`trading_status.rs`).
            self.refresh_status();
            return;
        }
        self.cold.node_floor = TradingState::Halted;
        self.hot.engine.trading_state = TradingState::Halted;
        for (_, e) in self.hot.extra_engines.iter_mut() {
            e.trading_state = TradingState::Halted;
        }
        let now = self.hot.engine.now_ms;
        self.write_snap(now);
        self.hot.dirty = true;
        self.refresh_status();
    }

    /// **The EXIT `Snapshot`** (the teardown's, `run_loop.rs`): the last record, after which nothing replays, so the one
    /// `Snapshot` that states what each engine held before a journal fence halt ([`JournalFenceHalt`]) instead of the
    /// halt itself. A clean stop restarts in those states; a crash restores from an earlier `Snapshot`, which states
    /// the halt. Without a fence halt it is `write_snap`.
    ///
    /// How often: once per core, at the run loop's teardown.
    pub(crate) fn write_exit_snap(&mut self, now_ms: i64) {
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            fence.at_exit = true;
        }
        self.write_snap(now_ms);
    }

    /// Write-ahead-journal a client-synthesized venue event as the `Ingest::Event` record a real
    /// venue event rides. Moves `event` through a temporary `Ingest` wrapper so the append borrows it
    /// (no clone) and hands it straight back for the fold. No-op passthrough when journaling is off.
    ///
    /// How often: once per own-book event pumped on a core whose hooks around a fold are live (`pump_published`: a
    /// journaling or a reporting core); never on a history core, which folds its own book's events in place.
    pub(crate) fn journal_pumped_event(&mut self, now_ms: i64, event: Event) -> Event {
        if self.rare & RARE_JOURNAL == 0 {
            return event;
        }
        let ingest = Ingest::Event(event);
        self.journal_command(now_ms, &ingest);
        let Ingest::Event(event) = ingest else { unreachable!("wrapped an Event just above") };
        event
    }

    /// The write-ahead of `msg` at `now_ms` as a `Command` record, on a journaling core (the caller tested
    /// [`RARE_JOURNAL`]): the append and its count toward the `Snapshot` cadence. Out of line, so the fold that calls
    /// it ([`Self::dispatch`], [`Self::journal_pumped_event`]) names no journal.
    ///
    /// How often: once per journaled message on a journaling core (`dispatch`, `journal_pumped_event`); never on a
    /// history core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(crate) fn journal_command(&mut self, now_ms: i64, msg: &Ingest) {
        self.cold
            .journal
            .get_mut()
            .expect("journaled implies journal.is_some()")
            .append_command(now_ms, msg)
            .expect("journal append");
        self.cold.journaled_since_snap += 1;
    }

    /// **Journal what the OMS states after one fold** (`vike_journal::JournalRecord::ExecutionReport`): the report
    /// `cause` owes on engine `engine_index`, `ring` the account whose stream carried it, `now_ms` the fold's clock
    /// (`runtime/execution_report.rs`). Counts in `journaled_since_snap` like every record, and every caller
    /// writes it before any `Snapshot` its cause can be followed by. Cold and out of line: a fold reaches it only
    /// for an event naming an order. NO-OP without a journal. On a REPLAY core this is the collect arm: the report
    /// goes into the scratch journal under the scratch cause, and the refold reads it back and places it under the
    /// source journal's cause (`crates/vike-core/src/replay/refold.rs`'s `replayed_reports`). An order whose pre-trade
    /// decision read market data the journal does not hold (`vike_execution::Engine::market_dependent`, a mark the
    /// replay does not have) may have been decided otherwise live, so none of its reports is regenerated: the
    /// replay core journals an `ExecutionReportsUnverified` marker of it instead
    /// (`vike_journal::JournalReportsUnverifiedCause::MarketData`), placed like a report. The live core never asks.
    /// The replay core states here too what its account booked for a fill it folded, in memory, for the boot's
    /// closed-trade ledgers (`crates/vike-core/src/runtime/cold/closed_trades.rs`'s `record_tail_fill`).
    ///
    /// The CAUSE is read here, off the journal, so the fold stores nothing for it: the newest record that is not a
    /// report (the venue event's own `Command`, the pumped event's, the submit's `Command` or `StrategySubmit`, a
    /// minted order's `MintedSubmit`). `CoreCold::report_run` is the run of reports appended back to back, which
    /// is skipped.
    ///
    /// How often: once per fold of an event naming an order, and once per order registered, on a core that journals
    /// execution reports (`RARE_EXECUTION_REPORTS`); never on a history core (it writes no journal).
    #[cold]
    #[inline(never)]
    pub(crate) fn journal_execution_report(
        &mut self,
        engine_index: Option<usize>,
        cause: crate::runtime::execution_report::ExecutionReportCause<'_>,
        ring: Option<AccountRef>,
        now_ms: i64,
    ) {
        // a replay core's alone: one `Option` read on every other core
        if self.cold.closed_tail_recorder.is_some() {
            self.record_tail_fill(engine_index, &cause);
        }
        if self.rare & RARE_EXECUTION_REPORTS == 0 {
            return;
        }
        let Some(next) = self.cold.journal.as_ref().map(vike_journal::Journal::next_sequence)
        else {
            return;
        };
        let (run_first, run_end) = self.cold.report_run;
        let caused_by = if run_end == next { run_first } else { next }.saturating_sub(1);
        let Some(report) = self.execution_report(engine_index, &cause, ring, caused_by, now_ms)
        else {
            return;
        };
        let market_dependent = self.hot.config.replay_core
            && (0..=self.hot.extra_engines.len())
                .any(|i| self.engine(i).market_dependent.contains(&report.order_client_id));
        let Some(j) = self.cold.journal.get_mut() else { return };
        // a marker rides the report run as a report would, so the next report's cause is unchanged
        let sequence = if market_dependent {
            j.append_execution_reports_unverified(
                now_ms,
                "",
                (caused_by, caused_by),
                (Some(now_ms), Some(now_ms)),
                std::slice::from_ref(&report.order_client_id),
                &[vike_journal::JournalReportsUnverifiedCause::MarketData { count: 1 }
                    .error_code()],
            )
        } else {
            j.append_execution_report(now_ms, &report)
        }
        .expect("journal append");
        self.cold.journaled_since_snap += 1;
        self.cold.report_run =
            if sequence == run_end { (run_first, sequence + 1) } else { (sequence, sequence + 1) };
    }

    /// **Journal what the boot restore owes the execution stream** (`CoreConfig::owed_execution_reports`, package 2's
    /// C.1b), once, right after the journal opens, before the boot `Snapshot` and the first dispatch: the unverified
    /// window, said at ERROR, then each report a crash cut off, regenerated, under a sequence of its own and its
    /// cause's clock, its error written from the words the refold kept. Each counts in `journaled_since_snap`, and the reports are a report run, so the next report's
    /// cause is never one of them. Returns the ring notes that say so, which the caller puts after the restore's own.
    /// A journal-less core writes nothing.
    ///
    /// How often: once per boot, at assembly.
    pub(crate) fn journal_owed_execution_reports(&mut self) -> Vec<PendingNote> {
        let owed = std::mem::take(&mut self.hot.config.owed_execution_reports);
        // the window's ids are keys of the core's table, which the boot read the journal under
        // (`CoreConfig::order_sessions`): written as they are
        let sessions = std::sync::Arc::clone(self.hot.engine.registry.sessions());
        let Some(j) = self.cold.journal.get_mut() else { return Vec::new() };
        if let Some(u) = &owed.unverified {
            let causes: Vec<_> = u.causes.iter().map(|c| c.error_code()).collect();
            j.append_execution_reports_unverified(
                u.now_ms,
                &u.journal_id,
                (u.after_sequence, u.through_sequence),
                (u.from_ms, u.to_ms),
                &u.order_client_ids,
                &causes,
            )
            .expect("journal append");
            self.cold.journaled_since_snap += 1;
        }
        for (at, (now_ms, report)) in owed.reports.iter().enumerate() {
            // the error from the words the refold kept, interned again now: the report's own code may name texts the
            // boot has since dropped from the table, and this record is permanent (`OwedExecutionReports::kept_errors`)
            let relived;
            let report = match owed.kept_errors.get(at) {
                Some(Some(kept)) => {
                    relived = vike_model::orders::ExecutionReport {
                        error: Some(vike_errors::NestedError::new(kept.code())),
                        ..report.clone()
                    };
                    &relived
                }
                _ => report,
            };
            let sequence = j.append_execution_report(*now_ms, report).expect("journal append");
            self.cold.journaled_since_snap += 1;
            let (run_first, run_end) = self.cold.report_run;
            self.cold.report_run = if sequence == run_end {
                (run_first, sequence + 1)
            } else {
                (sequence, sequence + 1)
            };
        }
        use crate::replay::{NoteCoreJournalCauses, NoteCoreJournalRestore, NoteCoreJournalStamp};
        let mut lines = Vec::new();
        if !owed.reports.is_empty() {
            let note = NoteCoreJournalRestore::ReportsRejournaled { count: owed.reports.len() };
            tracing::info!(target: "vike_core::replay", "{note}");
            lines.push(note.into());
        }
        if let Some(u) = owed.unverified {
            let stamp = |at: Option<i64>| {
                at.map_or(NoteCoreJournalStamp::Unknown, |ms| NoteCoreJournalStamp::At { ms })
            };
            let (journal_id, first, last) =
                (u.journal_id, u.after_sequence + 1, u.through_sequence);
            let (from, to) = (stamp(u.from_ms), stamp(u.to_ms));
            let causes = NoteCoreJournalCauses::of(&u.causes);
            // the ids said as their text for the operator's line, the one place they are shown
            let names: Vec<vike_model::OrderClientId> =
                u.order_client_ids.iter().map(|&key| sessions.render(key)).collect();
            // the log names every id, the ring note the kit's capped list (`NoteCoreJournalRestore::log_line`)
            let every_id = NoteCoreJournalRestore::every_id(names.iter());
            let note = if names.is_empty() {
                NoteCoreJournalRestore::ReportsUnverified {
                    journal_id,
                    first,
                    last,
                    from,
                    to,
                    causes,
                }
            } else {
                let orders = vike_errors::List::texts(&names);
                NoteCoreJournalRestore::ReportsUnverifiedOrders {
                    journal_id,
                    first,
                    last,
                    from,
                    to,
                    causes,
                    orders,
                }
            };
            tracing::error!(target: "vike_core::replay", "{}", note.log_line(every_id.as_deref()));
            lines.push(note.into());
        }
        lines
    }

    /// **Journal every account's open positions as this boot holds them** (`vike_journal::JournalRecord::PositionSnapshot`,
    /// the broker's start-of-day statement): once, at the end of the assembly (after
    /// [`Self::journal_owed_execution_reports`] and any boot `Snapshot`) and before the first dispatch, so a reader of the execution stream opens an account's window from the latest snapshot at or
    /// before it and that account's reports after it. A book is stated only where it IS the account's position:
    /// a PAPER book always (the core is its venue), a venue account's when the restore folded the journal
    /// (`CoreConfig::position_snapshot`) and put a journaled book back on its engine (`restored`, engine indices).
    /// Every other account, and every account the core runs no engine for (`CoreConfig::not_running`), says why its
    /// positions are unknown, never a guess. Nothing without a basis (a core no boot restore applied to) or a journal,
    /// and nothing on a replay core. An observation, so it does not count in `journaled_since_snap`, and a failed
    /// append is a warning (a reader then finds no snapshot and refuses in words).
    ///
    /// How often: once per boot, at assembly.
    pub(crate) fn journal_position_snapshot(&mut self, restored: &[usize]) {
        let Some(basis) = self.hot.config.position_snapshot.take() else { return };
        if self.cold.journal.is_none() || self.hot.config.replay_core {
            return;
        }
        let mut accounts = Vec::with_capacity(self.hot.extra_engines.len() + 1);
        for index in 0..=self.hot.extra_engines.len() {
            let engine = self.engine(index);
            // a stand-in (a placeholder) is no account's book, and a key of another venue names no account of
            // this one: their reports name none either
            let label = label_on_venue(engine.route_key, engine.venue);
            let (false, Some(label)) = (engine.stand_in, label) else {
                continue;
            };
            let unknown = match &basis {
                _ if engine.tier == vike_model::AccountTier::Paper => None,
                crate::replay::PositionSnapshotBasis::NotFolded(why) => Some(why.error_code()),
                crate::replay::PositionSnapshotBasis::Folded if !restored.contains(&index) => {
                    Some(JournalPositionUnknownCause::NoJournaledBook.error_code())
                }
                crate::replay::PositionSnapshotBasis::Folded => None,
            };
            let positions = match unknown {
                Some(_) => Vec::new(),
                None => engine
                    .account
                    .positions
                    .iter()
                    .filter(|(_, p)| p.size != 0.0)
                    .map(|((key, side), p)| vike_model::AccountVenuePosition {
                        venue: key.venue,
                        symbol: key.symbol,
                        position_side: *side,
                        size: p.size,
                        average_price: p.average_price,
                    })
                    .collect(),
            };
            accounts.push(vike_journal::JournalPositionSnapshotAccount {
                venue: engine.venue,
                account: label,
                positions,
                unknown,
            });
        }
        // shortcut: an account that joins LATE (`late_join.rs`) gets no snapshot of its own until the next boot, so its
        // windows refuse ("no engine runs the account") till then; journal one at its join the day that bites.
        for row in &self.hot.config.not_running {
            if let vike_model::accounts::account_keys::AccountNamed::Known(account) = &row.account {
                accounts.push(vike_journal::JournalPositionSnapshotAccount {
                    venue: account.venue,
                    account: account.label,
                    positions: Vec::new(),
                    unknown: Some(
                        JournalPositionUnknownCause::NotRunning { reason: row.reason.clone() }
                            .error_code(),
                    ),
                });
            }
        }
        let now_ms = self.hot.config.clock.now_ms();
        if let Some(journal) = self.cold.journal.get_mut()
            && let Err(e) = journal.append_position_snapshot(now_ms, &accounts)
        {
            tracing::warn!(
                target: "vike_journal",
                error = %e,
                "failed to append the boot's position snapshot: an account report opening after this boot refuses"
            );
        }
    }
}
