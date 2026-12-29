//! What a boot restore REPORTS: the outcome's accessors, the startup line it logs, and what it hands the core's config.

use super::*;
use crate::emulator::{OrderEmulationArm, OrderEmulationFire};

impl RestoreReport {
    /// No journal: [`RestoreOutcome::Off`], nothing to apply and no line.
    pub fn off() -> Self {
        RestoreReport {
            outcome: RestoreOutcome::Off,
            dir: None,
            state: None,
            lost_held_exits: Vec::new(),
            recent_order_client_ids: Vec::new(),
            strategy_files: Vec::new(),
            owed: OwedExecutionReports::default(),
            replayed: None,
            downtime_ms: None,
            sessions: None,
            report: Report::default(),
        }
    }

    pub(super) fn fresh(dir: &Path, why: &str) -> Self {
        RestoreReport {
            outcome: RestoreOutcome::Fresh { why: why.to_string() },
            dir: Some(dir.to_path_buf()),
            ..Self::off()
        }
    }

    /// How deep the restore went.
    pub fn outcome(&self) -> &RestoreOutcome {
        &self.outcome
    }

    /// The restored order client id session and counter, `None` when nothing was restored.
    pub fn order_client_id_session(&self) -> Option<&(String, u64)> {
        self.state.as_ref().map(|s| &s.order_client_id_session)
    }

    /// The restored arm-id counter (0 when nothing was restored).
    pub fn arm_sequence(&self) -> u64 {
        self.state.as_ref().map_or(0, |s| s.arm_sequence)
    }

    /// The engine snapshots whose account state the core puts back by route key.
    pub fn restored_engines(&self) -> &[EngineSnapshot] {
        self.state.as_ref().map(|s| s.engines.as_slice()).unwrap_or(&[])
    }

    /// The resting-order ownership candidates, each by its key ([`Self::render`] says its text).
    pub fn journal_orders(&self) -> &[OrderOwnerCandidate] {
        self.state.as_ref().map(|s| s.journal_orders.as_slice()).unwrap_or(&[])
    }

    /// The text of `key`, a key of what this restore holds (a candidate's), under the table the journal was read
    /// under: for a host's reader of text (the tradehub's boot prefetch hints). Empty when nothing was read.
    ///
    /// How often: once per candidate, once per boot, and in tests.
    pub fn render(&self, key: OrderIdKey) -> vike_model::OrderClientId {
        self.sessions.as_ref().map(|sessions| sessions.render(key)).unwrap_or_default()
    }

    /// The restored conditional books, in fire order.
    pub fn conditionals(&self) -> &[JournalSnapshotOrderEmulationArm] {
        self.state.as_ref().map(|s| s.order_emulation_arms.as_slice()).unwrap_or(&[])
    }

    /// The restored contingency book.
    pub fn contingencies(&self) -> &[JournalSnapshotContingency] {
        self.state.as_ref().map(|s| s.contingencies.as_slice()).unwrap_or(&[])
    }

    /// What the flattens still out had taken (D6), each until its close ends.
    pub fn takes(&self) -> &[vike_journal::JournalOrderTakeClose] {
        self.state.as_ref().map(|s| s.takes.as_slice()).unwrap_or(&[])
    }

    /// Where each gateway's per-account event ring stood in the engine state this restore hands
    /// back (journal v18), one `(route key, cursor)` per account: the resume point a trade session
    /// presents so the gateway replays what the tradehub missed while it was down. After a Full
    /// restore, per route key the cursor of the LAST `GatewayEvent` record, else the latest `Snapshot`'s;
    /// after a snap-only one the latest `Snapshot`'s, never advanced (the tail's events were not folded
    /// into any engine). Empty when nothing was restored (no journal, a fresh or broken one) or the
    /// journal never held a gateway event, and an account absent from it must open its session with
    /// NO cursor (a reconcile then recovers what it missed).
    pub fn gateway_cursors(
        &self,
    ) -> &[(vike_model::accounts::account_keys::AccountRef, EventRingCursor)] {
        self.state.as_ref().map(|s| s.gateway_cursors.as_slice()).unwrap_or(&[])
    }

    /// The held exits a broken journal lost (empty unless [`RestoreOutcome::Broken`]).
    pub fn lost_held_exits(&self) -> &[RestoreLostHeldExit] {
        &self.lost_held_exits
    }

    /// THE LATE-RETRY MEMORY (decision 0270, D7): `(order client id, created_ms)` of every id the journal
    /// says the node used, built ONCE here as the union of the base `Snapshot`'s carried memory, every order of
    /// its engine registries (ended ones too; one rebuilt from a venue report, which has no `created_ms`,
    /// at the `Snapshot`'s own time), and every id the tail used (minted, or named by a command, answered or
    /// not), pruned to the window at the restore's own clock read and capped (`prune_carried`). A journal
    /// with records and no checkpoint remembers its records' ids; a fresh, broken or absent one nothing. Held as keys of
    /// the table the journal was read under (what [`Self::apply_to`] hands the core), said here as their texts: for a
    /// door that matches what a person types (the tradehub's control door).
    ///
    /// How often: once per boot, and in tests.
    pub fn recent_order_client_ids(&self) -> Vec<(vike_model::OrderClientId, i64)> {
        let Some(sessions) = &self.sessions else { return Vec::new() };
        self.recent_order_client_ids.iter().map(|&(key, at)| (sessions.render(key), at)).collect()
    }

    /// WHICH VERSION OF THE FILE TRADED: `(mount id, strategy file)` of every mount the journal names, in
    /// the order it first names them: the latest `Snapshot`'s own rows, then each
    /// `vike_journal::JournalRecord::StrategyFileMounted` after it (a later one replaces its mount's), or
    /// every such record of a journal with no `Snapshot`. Read from whatever was readable, so a broken journal
    /// still says it; each is also a note ([`Self::notes`]). Empty for a journal that never mounted a file.
    pub fn strategy_files(&self) -> &[(vike_model::MountId, JournalStrategyFile)] {
        &self.strategy_files
    }

    /// WHAT THE EXECUTION STREAM IS OWED (package 2's C.1b, `crate::replay::OwedExecutionReports`): the reports a
    /// crash cut off that the refold regenerated, and the window it could not regenerate, which the next core
    /// journals before its boot `Snapshot`. Empty when nothing is owed.
    pub fn owed_execution_reports(&self) -> &OwedExecutionReports {
        &self.owed
    }

    /// The notes the restore puts on the core's recent-events ring (and logs), after its line.
    pub fn notes(&self) -> &[NoteCoreJournalRestore] {
        &self.report.notes
    }

    /// THE startup line, `None` when the journal is off: `journal restore: <outcome> from <dir>
    /// (…counts…)` (`NoteCoreJournalRestore::Started`, `StartedCounted` with the counts of a restore that put state
    /// back). One per boot.
    pub fn startup_note(&self) -> Option<NoteCoreJournalRestore> {
        let dir = self.dir.as_deref()?.display().to_string();
        let outcome = match &self.outcome {
            RestoreOutcome::Off => return None,
            RestoreOutcome::Fresh { why } => NoteCoreJournalOutcome::Fresh { why: why.clone() },
            RestoreOutcome::Full => NoteCoreJournalOutcome::Full,
            RestoreOutcome::SnapOnly { why } => {
                NoteCoreJournalOutcome::SnapOnly { why: why.clone() }
            }
            RestoreOutcome::TornTail { cause, refolded: true, .. } => {
                NoteCoreJournalOutcome::TornRefolded { cause: cause.as_str() }
            }
            RestoreOutcome::TornTail { cause, refolded: false, .. } => {
                NoteCoreJournalOutcome::TornSnapOnly { cause: cause.as_str() }
            }
            RestoreOutcome::Broken { cause, moved_to: Some(p) } => {
                NoteCoreJournalOutcome::BrokenMoved {
                    cause: cause.as_str(),
                    path: p.display().to_string(),
                }
            }
            RestoreOutcome::Broken { cause, moved_to: None } => {
                NoteCoreJournalOutcome::BrokenNotMoved { cause: cause.as_str() }
            }
        };
        // a restore puts state back only from a `Snapshot`, whose sequence it then always has
        let (Some(s), Some(seq)) = (&self.state, self.report.snap_sequence) else {
            return Some(NoteCoreJournalRestore::Started { outcome, dir });
        };
        let (tail, wakers) = (self.report.tail_records, self.report.skipped_wakers);
        let (engines, orders, arms) =
            (s.engines.len(), s.journal_orders.len(), s.order_emulation_arms.len());
        let held = s.contingencies.iter().filter(|c| c.held_request.is_some()).count();
        let counts = if wakers > 0 {
            NoteCoreJournalCounts::Wakers { seq, tail, wakers, engines, orders, arms, held }
        } else {
            NoteCoreJournalCounts::Plain { seq, tail, engines, orders, arms, held }
        };
        Some(NoteCoreJournalRestore::StartedCounted { outcome, dir, counts })
    }

    /// Log [`Self::startup_note`] and every note, once, each in its words, at the outcome's level: INFO for a full or
    /// fresh restore, WARN for a snap-only or torn one, ERROR for a broken journal. A note whose id list its `List` cut
    /// short names every id (`NoteCoreJournalRestore::log_line`). Nothing when the journal is off.
    pub fn log_startup_line(&self) {
        let Some(line) = self.startup_note() else { return };
        let every_id = |note: &NoteCoreJournalRestore| {
            let id = note.id();
            self.report.every_id.iter().find(|(of, _)| *of == id).map(|(_, ids)| ids.as_str())
        };
        let lines = std::iter::once(&line)
            .chain(self.report.notes.iter())
            .map(|note| note.log_line(every_id(note)));
        match &self.outcome {
            RestoreOutcome::Off => {}
            RestoreOutcome::Full | RestoreOutcome::Fresh { .. } => {
                for l in lines {
                    tracing::info!(target: "vike_core::replay", "{l}");
                }
            }
            RestoreOutcome::SnapOnly { .. } | RestoreOutcome::TornTail { .. } => {
                for l in lines {
                    tracing::warn!(target: "vike_core::replay", "{l}");
                }
            }
            RestoreOutcome::Broken { .. } => {
                for l in lines {
                    tracing::error!(target: "vike_core::replay", "{l}");
                }
            }
        }
    }

    /// THE RESTORE WALK (R28–R30): bring each restored Last-lane STOP arm (a plain stop, a stop-limit, and any trailing,
    /// activation or adjustable arm) from the journal clock its terms are as of (the base `Snapshot`'s, or a crash-tail
    /// arm's own `OrderEmulationArmed`) up to `now_ms`,
    /// over the closed bars `read(venue, symbol, since, now_ms)` returns with its note on a hole in them, by
    /// [`Self::walked_arm`]. `read` returns the bars that CLOSE after `since` and by `now_ms`, the one forming at
    /// `since` too. A BAR-LAW arm walks that one in full, as the live core judges such an arm on every closed bar in
    /// full at its close (`CoreThread::fire_conditionals_on_bar`), so the walk is what the node would have done had it
    /// not crashed; dropping it lost a whole bar at the mount's interval. A TICK-LAW arm (`ticks(row)`: one a tick lane
    /// judges, a core-held reduce-only arm, any arm under the profile's `conditionals_on_ticks`, a paper engine's arm)
    /// walks from the first bar that OPENS at or after `since`: the ticks judged the bar forming at it up to `since`
    /// (R15's "a bar its ticks judged does not judge again"), its prices before an arm armed in it included, and its
    /// rest is downtime, a feed gap under the same rule. No bar, or a read that fails, leaves the arm as the journal
    /// left it and says so in a note; the first failed read ends the walk. It fires nothing and writes no record.
    ///
    /// A window that CROSSED an arm (the backtest exits there) restores it as that fire carries it and marks it
    /// crossed, said in a note: the next core fires it at its first live price, wherever that price is
    /// (`CoreConfig::restored_crossed_arms`; the owner's ruling A of 2026-12-09, and his «yes» the same day that it
    /// holds for a plain stop and a stop-limit too). A market- or limit-if-touched take-profit is not read: one the
    /// downtime touched rests at its level and fires when a live price touches it again (the owner's ruling «Б» of
    /// 2026-12-09); a trailing one trails, so it is walked as a stop. Nor is a Mark-lane arm (it moves on marks no
    /// store keeps). Generic, so it is compiled in its caller; the walk itself is [`Self::walked_arm`].
    pub fn walk_arms(
        &mut self,
        now_ms: i64,
        ticks: impl Fn(&vike_journal::JournalSnapshotOrderEmulationArm) -> bool,
        mut read: impl FnMut(
            &str,
            &str,
            i64,
            i64,
        ) -> Result<(Vec<vike_marketdata::Bar>, Option<String>), String>,
    ) {
        let Some(BootState { order_emulation_arms, arms_since, crossed, .. }) = self.state.as_mut()
        else {
            return;
        };
        let mut failed: Option<String> = None;
        let mut unwalked = 0usize;
        for row in order_emulation_arms.iter_mut() {
            let Some(armed) = OrderEmulationArm::from_record(&row.terms) else { continue };
            let o = &armed.order;
            let stop =
                matches!(o.kind, vike_model::OrderKind::Stop | vike_model::OrderKind::StopLimit)
                    || o.trail.is_some()
                    || o.trail_percent.is_some()
                    || o.adjust.is_some();
            let last = matches!(armed.trigger_by, None | Some(vike_model::TriggerBy::Last));
            let Some(&since) = arms_since.get(&row.arm_id) else { continue };
            if !stop || !last {
                continue;
            }
            if failed.is_some() {
                unwalked += 1;
                continue;
            }
            let (venue, symbol) = (row.terms.venue, row.terms.symbol);
            let arm = self
                .sessions
                .as_deref()
                .map(|s| s.render(row.arm_id).to_string())
                .unwrap_or_default();
            let (mut bars, hole) = match read(venue.word(), symbol.as_str(), since, now_ms) {
                Ok(read) => read,
                Err(e) => {
                    failed = Some(e);
                    unwalked += 1;
                    continue;
                }
            };
            if let Some(hole) = hole {
                let arm = arm.clone();
                self.report.notes.push(NoteCoreJournalRestore::ArmHole {
                    arm,
                    venue,
                    symbol,
                    hole,
                });
            }
            bars.sort_by_key(|b| b.timestamp);
            // a tick-law arm: its ticks judged the bar forming at `since` up to it, and the rest of it is downtime
            let opened = ticks(&*row);
            if opened {
                bars.retain(|b| b.timestamp >= since);
            }
            if bars.is_empty() {
                let now = now_ms;
                self.report.notes.push(if opened {
                    NoteCoreJournalRestore::ArmNotWalkedOpened { arm, venue, symbol, since, now }
                } else {
                    NoteCoreJournalRestore::ArmNotWalked { arm, venue, symbol, since, now }
                });
                continue;
            }
            let (walked, fired) = Self::walked_arm(&armed, &bars);
            let (was, fires) = (armed.trigger_level(), walked.trigger_level());
            match fired {
                Some((at, fire)) => {
                    self.report.notes.push(NoteCoreJournalRestore::ArmCrossed {
                        arm,
                        venue,
                        symbol,
                        at,
                        fires,
                        was,
                    });
                    crossed.push((row.arm_id, fire));
                }
                None if walked != armed => {
                    let bars = bars.len();
                    self.report.notes.push(NoteCoreJournalRestore::ArmWalked {
                        arm,
                        venue,
                        symbol,
                        bars,
                        since,
                        was,
                        fires,
                    });
                }
                None => {}
            }
            if walked != armed {
                let (reduce_only, named) =
                    (row.terms.reduce_only, row.terms.order_client_id.take());
                row.terms = vike_journal::OrderEmulationRecord::of_arm(
                    venue,
                    symbol,
                    &walked.order,
                    walked.trigger_by,
                    reduce_only,
                );
                row.terms.order_client_id = named;
            }
        }
        if let Some(error) = failed {
            self.report
                .notes
                .push(NoteCoreJournalRestore::ArmsNotWalked { error, count: unwalked });
        }
    }

    /// `arm` walked over `bars` in order by the very check a closed bar runs (`ConditionalArms::check_bar`, no
    /// sides): the arm as the first fire carries it (`OrderEmulationFire::armed`), with that bar's open time and the
    /// fire (keyed by `OrderIdKey::EMPTY`), else as the book holds it after the last bar.
    #[cold]
    #[inline(never)]
    pub fn walked_arm(
        arm: &OrderEmulationArm,
        bars: &[vike_marketdata::Bar],
    ) -> (OrderEmulationArm, Option<(i64, OrderEmulationFire)>) {
        let key = vike_model::orders::client_id::OrderIdKey::EMPTY;
        let mut book = crate::ConditionalArms::new();
        if !book.add(key, arm.clone()) {
            return (arm.clone(), None);
        }
        for bar in bars {
            if let Some(fire) = book.check_bar(bar, None).pop() {
                return (fire.armed.clone(), Some((bar.timestamp, fire)));
            }
        }
        let rested = book.iter().next().map(|(_, a)| a.clone());
        (rested.unwrap_or_else(|| arm.clone()), None)
    }

    /// Fill `config` with what the journal restores — the ONE writer of the restore fields, called
    /// by the paper and the live mount alike before the core is spawned. Off writes nothing; a
    /// broken journal writes only its notes and the held exits to tell; otherwise the order client id session,
    /// the arm counter, the books and their owners, the engine snapshots, the ownership candidates
    /// and the journal's ledgers (which `assemble_core` applies only where the ownership file has
    /// none), and the late-retry memory ([`Self::recent_order_client_ids`]). The risk limits are never touched.
    /// Setting `order_client_id_switch` with the session is what arms the core's one-time order client id session switch
    /// (`assemble_core`, decision 0270's D1). What the execution stream is owed is written whatever the outcome.
    pub fn apply_to(self, config: &mut CoreConfig) {
        let line = self.startup_note();
        let snap_sequence = self.report.snap_sequence;
        config.restore_notes.extend(line.into_iter().chain(self.report.notes).map(Into::into));
        config.lost_held_exits = self.lost_held_exits;
        config.recent_order_client_ids = self.recent_order_client_ids;
        config.owed_execution_reports = self.owed;
        config.position_snapshot = PositionSnapshotBasis::of(&self.outcome);
        config.restored_downtime_ms = self.downtime_ms;
        // the keys of the owed reports and of the state below are the read's: the next core reads them under it
        config.order_sessions = self.sessions.map(Box::new);
        let Some(s) = self.state else { return };
        config.order_client_id_session = Some(s.order_client_id_session);
        config.order_client_id_switch = true;
        config.arm_sequence = s.arm_sequence;
        config.order_emulation_arms = s.order_emulation_arms;
        config.restored_crossed_arms = s.crossed;
        config.conditional_owners = s.conditional_owners;
        config.contingencies = s.contingencies;
        config.held_releases = s.held_releases;
        config.emulated = s.emulated;
        config.restored_modifies = s.modifies;
        config.rebalances = s.rebalances;
        config.restored_engines = s.engines;
        // An account that waited for its venue is one more journaled engine to the next core: restored at its boot
        // when it runs then, kept waiting when it does not (`runtime/cold/late_join.rs`).
        config.restored_engines.extend(s.awaiting_engines);
        config.restored_snap_sequence = snap_sequence;
        config.journal_orders = s.journal_orders;
        config.mount_attribution = s.ledgers;
        config.mount_pnl_peaks = s.mount_pnl_peaks;
        config.takes = s.takes;
        config.gateway_cursors = s.gateway_cursors;
        config.closed_trades = s.closed_trades;
        config.closed_tail = s.closed_tail;
    }
}
