//! COLD: the journal's records, which no backtest path runs per bar, order or fill: a history core writes no journal
//! and folds its own book's events in place (so the cadence test `maybe_cadence_snap` is a live pump's), an arm or a
//! refusal id is minted only for a conditional or a refused intent, and a route key is read only for a linked group,
//! a flatten or a journaled record. The role's contract and types: `crates/vike-core/src/runtime/journaling.rs`.
//! The journal records of the minted arm and refusal ids, conditionals, strategy files and forecasts, the cadence snap and the route keys.
//!
//! The cadence snapshot fires from inside the single-writer fold — anything added there lands on the
//! gated thread (`maybe_cadence_snap`). The `journal` variant of `crates/vike-core/tests/runtime_latency.rs`
//! disables cadence snaps on purpose (`snapshot_every: u64::MAX`, to isolate the append);
//! `journal-snap` runs `JournalConfig::at`, the production config, and is the gate that covers them.
//! Keep both.

use crate::runtime::journaling::MAX_FORECASTS_PER_STEP;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Mint the next emulated-conditional `arm_id`, `{order_client_id_session}a{arm_sequence}`. The order-client-id-session
    /// prefix separates two concurrently-running cores; the suffix is the crate-local
    /// [`CoreCold::arm_sequence`] counter, NOT an order client id — see that field for why.
    ///
    /// Uniqueness across a RESTART (which deliberately restores the same `order_client_id_session`, and
    /// appends to the same journal directory) rests on `arm_sequence` being resumed too, via
    /// [`CoreConfig::arm_sequence`]/[`crate::replay::RestoredState::arm_sequence`]. A caller that restores
    /// the order client id session but leaves `arm_sequence` at 0 WILL re-emit pre-restart ids — and `arm_id` IS
    /// the disarm key (emulator PR-2: [`vike_model::OrderIntent::DisarmConditional`] targets the
    /// arm-id-keyed [`crate::emulator::ConditionalArms`]), so an ambiguous id would disarm the
    /// wrong arm. Restore both or neither.
    ///
    /// The arm lives under its KEY (decision 0317), the key a door's parse of the same text gives. A v2 session's is
    /// BUILT from the core's arm row (`apply/modify.rs`'s `arm_row`, the row that parse splits the text into) and the
    /// number, with no `format!` and no parse; the text is rendered from it once, for the arm's note (the journal writes
    /// the key, as its text's bytes). A
    /// v1 session's text is minted and parsed as before (no production session is v1: a boot switches it to v2), as is
    /// one the parse reads as foreign.
    ///
    /// How often: once per conditional armed (`cold/conditional.rs`: a stop or another emulated conditional), in a
    /// backtest and live; never for a plain order.
    pub(crate) fn mint_arm_id(&mut self) -> (OrderIdKey, OrderClientId) {
        let n = self.cold.arm_sequence;
        self.cold.arm_sequence += 1;
        if self.hot.order_client_id_gen.is_v2()
            && let Some(row) = self.arm_row()
            && let Some(key) =
                OrderIdKey::from_numbers(row, n, vike_model::orders::client_id::OrderIdSuffix::NONE)
        {
            let arm_id = self.name_of_key(key);
            debug_assert_eq!(
                arm_id.as_str(),
                format!("{}a{n}", self.hot.order_client_id_gen.session_str()),
                "an arm's key renders the text its session mints"
            );
            debug_assert_eq!(
                self.key_lookup(arm_id.as_str()),
                Some(key),
                "an arm's key is its text's"
            );
            return (key, arm_id);
        }
        // written in place, as `mint_refusal_id` writes its id: the session borrowed, then the number's digits
        let mut digits = [0u8; 20];
        let mut arm_id = OrderClientId::new(self.hot.order_client_id_gen.session_str());
        arm_id.push_str("a");
        arm_id.push_str(
            std::str::from_utf8(vike_model::orders::client_id::write_decimal(n, &mut digits))
                .unwrap_or_default(),
        );
        (self.hot.engine.registry.sessions().parse(arm_id.as_str()), arm_id)
    }

    /// Mint the next REFUSAL id, `{order_client_id_session}r{refusal_sequence}` — the handle an intent the drain
    /// refused is denied under. The [`Self::mint_arm_id`] idiom applied to a second non-order id
    /// sequence: session prefix (so two concurrently-running cores never collide) + its OWN
    /// crate-local counter ([`CoreCold::refusal_sequence`]), never the order client id generator.
    ///
    /// The separation is load-bearing, not cosmetic. A refused intent journals nothing and submits
    /// nothing, so an order client id drawn here would be spent with no record of it existing: every later
    /// order's order client id would run one ahead of the `order_client_id_sequence` a `Snapshot` records, and a restart resuming
    /// that journal would re-mint an already-used id. The `a`/`r` infixes also keep all three id
    /// spaces mutually unambiguous — a real order client id is `{session}{digits}`.
    ///
    /// The refusal is denied under its KEY (decision 0317's amendment of 2026-12-24), the key a door's parse of the
    /// same text gives, handed back beside the text. A v2 session's is BUILT from the core's refusal row
    /// (`apply/modify.rs`'s `refusal_row`, the row that parse splits the text into) and the number, with no parse, so a
    /// refusal adds nothing to the core's table (it was a foreign id there, one more per refused intent for the life
    /// of the process); the text is rendered from the key once, for the denial's words. A v1 session's text is written
    /// in place and parsed as before (no production session is v1: a boot switches it to v2), as is one of a session
    /// not of the generator's shape, which the parse reads as foreign.
    /// How often: once per intent the drain refuses (every hook of a strategy a trading status keeps refusing).
    pub(crate) fn mint_refusal_id(&mut self) -> (OrderClientId, OrderIdKey) {
        let n = self.cold.refusal_sequence;
        self.cold.refusal_sequence += 1;
        if self.hot.order_client_id_gen.is_v2()
            && let Some(row) = self.refusal_row()
            && let Some(key) =
                OrderIdKey::from_numbers(row, n, vike_model::orders::client_id::OrderIdSuffix::NONE)
        {
            let id = self.name_of_key(key);
            debug_assert_eq!(
                id.as_str(),
                format!("{}r{n}", self.hot.order_client_id_gen.session_str()),
                "a refusal's key renders the text its session mints"
            );
            debug_assert_eq!(
                self.key_lookup(id.as_str()),
                Some(key),
                "a refusal's key is its text's"
            );
            return (id, key);
        }
        let mut digits = [0u8; 20];
        let mut id = OrderClientId::new(self.hot.order_client_id_gen.session_str());
        id.push_str("r");
        id.push_str(
            std::str::from_utf8(vike_model::orders::client_id::write_decimal(n, &mut digits))
                .unwrap_or_default(),
        );
        let key = self.hot.engine.registry.sessions().parse(id.as_str());
        (id, key)
    }

    /// Journal one ARM's RESOLVED terms right after [`Self::mint_arm_id`] named it — the
    /// `append_minted_submit` precedent applied to `OrderIntent::ArmConditional` (the write-ahead
    /// `Command`/`StrategySubmit` for that intent cannot carry a TRAILING arm's extreme, which is
    /// seeded from a non-journaled mark). Counts against the same `journaled_since_snap` cadence
    /// as every other append — so an arming session reaches `snapshot_every` marginally sooner
    /// (one extra record per arm shifts the `Snapshot` cadence; arms are operator/strategy cadence, so
    /// this is a rounding effect on checkpoint spacing, never a write-amplification concern). NO-OP
    /// when journaling is off, so the desktop/no-journal path stays byte-identical; arming is
    /// order-cadence, never the per-market-message fold. `resolved` is lent: the append reads it, so the caller's
    /// record is not copied into this call.
    ///
    /// How often: once per conditional armed (`cold/conditional.rs`), and once per arm put back cut down after a
    /// close took it (`watchdog/closes.rs`), in a backtest and live; never for a plain order. With no journal (a
    /// history core) it returns at its one test.
    pub(crate) fn journal_conditional_armed(
        &mut self,
        now_ms: i64,
        arm: OrderIdKey,
        resolved: &vike_journal::OrderEmulationRecord,
    ) {
        if let Some(j) = self.cold.journal.get_mut() {
            j.append_conditional_armed(now_ms, arm, resolved).expect("journal append");
            self.cold.journaled_since_snap += 1;
        }
    }

    /// Journal the strategy FILE mount slot `i` opened on ([`CoreConfig::mount_strategy_files`]), once, as
    /// the mount opens: at assembly for a boot mount, in the runtime mount arm for one mounted live. Never
    /// per event. NO-OP without a journal or for a mount no file names, so such a core writes and reads
    /// nothing it did not before.
    ///
    /// How often: once per mount opened: at assembly for a boot mount, at the runtime mount arm for one mounted live.
    pub(crate) fn journal_strategy_file(&mut self, i: usize) {
        let mount_id = self.hot.mount_ids.slot(i);
        let Some(file) = self.hot.config.mount_strategy_files.get(&mount_id) else { return };
        let Some(j) = self.cold.journal.get_mut() else { return };
        let now_ms = self.hot.config.clock.now_ms();
        j.append_strategy_file_mounted(now_ms, mount_id, file).expect("journal append");
        self.cold.journaled_since_snap += 1;
    }

    /// **A BAR step's forecasts, journaled at the bar's CLOSE** (`ctx.now`, the bar's open, and the slot's bar length
    /// by `vike_marketdata::interval::bar_close`, the instant the step's `OrderBroker::now` answered): a bar
    /// step decides there (decision 0271), so that is when its forecasts were decided, and
    /// `StudyContext::forecasts_as_of` and the drift watch read `ts` as that instant. `ctx.now`, by which the step's
    /// orders, refusals and lifetimes are judged, stays the bar's open, as the simulator's `now` field does. Taken
    /// out of `ctx`, so the drain journals none of them again; an interval with no length stamps the open. The length
    /// is the slot's ([`CoreThread::mount_bar_ms`], no interval text read): a trade-count bar's own width, which the
    /// count fold writes there for its step (decision 0315). One `is_empty()` for a step that published none. Cold and
    /// out of line: its bar-step caller (`drain_step_buffered`) asks `is_empty()` first, and inlined there it cost every
    /// step that buffered an order instructions (F0: `core` +0.19 instr a bar).
    ///
    /// How often: once per bar step that published a forecast where the caller asks `is_empty()` first
    /// (`strategy_drive.rs`), and once per bar step of the hook lanes that call it unasked
    /// (`strategy_drive/hooks.rs`), where it returns at its first test; in a backtest and live.
    #[cold]
    #[inline(never)]
    pub(crate) fn journal_bar_forecasts(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        ctx: &mut LiveBrokerState,
    ) {
        // Off (`sinks.forecasts`, REVIEW-LIVE-MONEY M1): left in `ctx`, where the drain drops them unjournaled.
        if ctx.forecasts.is_empty() || !self.hot.config.journal_forecasts {
            return;
        }
        // a count slot's `-1` between bars is a bar of no width (`CoreThread::count_rest_ms`)
        let bar_ms = self.mount_bar_ms(mount_index).max(0);
        let forecasts = std::mem::take(&mut ctx.forecasts);
        self.journal_forecasts(
            mount_index,
            venue,
            symbol,
            vike_marketdata::interval::bar_close(ctx.now, bar_ms),
            &forecasts,
        );
    }

    /// Journal the FORECASTS mount slot `mount_index`'s strategy published in one step (book W35), at `decided_ms`:
    /// its broker's `now`, or a bar step's close ([`Self::journal_bar_forecasts`]). One
    /// `vike_journal::JournalRecord::Forecast` each, on the mount's `venue` (its word written in the record), a
    /// forecast that named no symbol on `symbol` (the dispatching series', as an order that names none). At most
    /// [`MAX_FORECASTS_PER_STEP`], in the order published; the rest are refused in words and counted
    /// (REVIEW-LIVE-MONEY M3), here so the bar step and the drain share the one cap. Called only for a step that
    /// published one, so cold: never the per-market-message fold. NO-OP without a journal.
    ///
    /// How often: once per step that published a forecast on a core told to journal them
    /// (`CoreConfig::journal_forecasts`); never for a step that published none.
    #[cold]
    #[inline(never)]
    pub(crate) fn journal_forecasts(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        decided_ms: i64,
        forecasts: &[(Option<String>, vike_model::Forecast)],
    ) {
        let kept = forecasts.len().min(MAX_FORECASTS_PER_STEP);
        if kept < forecasts.len() {
            self.refuse_forecasts(mount_index, forecasts.len() - kept);
        }
        let Some(j) = self.cold.journal.get_mut() else { return };
        let mount_id = self.hot.mount_ids.get(mount_index).unwrap_or_default();
        for (named, forecast) in &forecasts[..kept] {
            let symbol = named.as_deref().map_or(symbol, vike_marketdata::Symbol::new);
            j.append_forecast(decided_ms, mount_id, venue, symbol, *forecast)
                .expect("journal append");
            self.cold.journaled_since_snap += 1;
        }
    }

    /// Refuse, in words, the `refused` forecasts mount slot `mount_index`'s step published past
    /// [`MAX_FORECASTS_PER_STEP`] (REVIEW-LIVE-MONEY M3): none of them is journaled, and they are counted in
    /// [`CoreCold::forecasts_refused`]. Said when the mount's running count crosses a power of two (its first
    /// refusal, then ever more rarely), so a strategy that overflows every step costs the log a few dozen lines in
    /// its whole life and the fold never one line a step. Cold: only a step over the cap reaches it.
    ///
    /// How often: once per step that published more than `MAX_FORECASTS_PER_STEP` forecasts.
    #[cold]
    #[inline(never)]
    pub(crate) fn refuse_forecasts(&mut self, mount_index: usize, refused: usize) {
        let Some(number) = self.hot.mount_ids.get(mount_index) else { return };
        let total = self.cold.forecasts_refused.get_or_default(number);
        let before = *total;
        *total = total.saturating_add(refused as u64);
        if before == 0 || total.ilog2() > before.ilog2() {
            tracing::warn!(
                target: "vike_core::runtime::journaling::records",
                mount_id = number.name(),
                refused,
                refused_in_all = *total,
                "a step published more than {MAX_FORECASTS_PER_STEP} forecasts: the {refused} past the cap \
                 were REFUSED and not journaled (the first {MAX_FORECASTS_PER_STEP} were)"
            );
        }
    }

    /// Journal one conditional's DISARM, write-ahead of the book mutation (the
    /// [`Self::journal_conditional_armed`] twin, emulator PR-2). Called ONLY for an actual disarm
    /// — an unknown-id refusal writes nothing. NO-OP when journaling is off; disarming is
    /// command cadence, never the per-market-message fold. The record names the arm by its key (`arm`): nothing is
    /// rendered.
    ///
    /// How often: once per conditional actually disarmed (an intent's disarm, a core-held stop dropped or cleared),
    /// in a backtest and live; never for a plain order. With no journal (a history core) it returns at its one test.
    pub(crate) fn journal_conditional_disarmed(&mut self, now_ms: i64, arm: OrderIdKey) {
        if let Some(j) = self.cold.journal.get_mut() {
            j.append_conditional_disarmed(now_ms, arm).expect("journal append");
            self.cold.journaled_since_snap += 1;
        }
    }

    /// Cadence-snapshot check, shared with [`dispatch`](Self::dispatch)'s tail via the same
    /// `journaled_since_snap` counter: fire a full-state `Snapshot` once the write-ahead counter reaches
    /// `snapshot_every`. `pump_client` needs its own copy because its journaled events land AFTER
    /// `dispatch`'s tail check has already run (and, on the bar-close path, `dispatch`'s tail check
    /// is skipped entirely — that message is not exec-lane) — so without this, a paper-only workload
    /// would never checkpoint until shutdown. No-op when journaling is off.
    ///
    /// ⚠ It fires INSIDE a pump, so a fill the pump folded may still wait for its mount and is then in the account and
    /// not in the mount's ledger ([`Self::write_snap_after_delivery`] cannot drain here). An in-process client's
    /// only (paper, a test's): a venue's events take `dispatch`'s cadence, which delivers first.
    ///
    /// How often: once per own-book event pumped on a core whose hooks around a fold are live (`pump_published`: a
    /// journaling or a reporting core); never on a history core, which folds its own book's events in place.
    pub(crate) fn maybe_cadence_snap(&mut self, now_ms: i64) {
        if self.rare & RARE_JOURNAL != 0 {
            self.cadence_snap_if_due(now_ms);
        }
    }

    /// [`Self::maybe_cadence_snap`]'s count and `Snapshot` on a journaling core, out of line.
    ///
    /// How often: once per own-book event a journaling core pumps (`maybe_cadence_snap`); never on a history core (it
    /// writes no journal).
    #[cold]
    #[inline(never)]
    fn cadence_snap_if_due(&mut self, now_ms: i64) {
        if self.cold.journaled_since_snap
            >= self
                .hot
                .config
                .journal
                .as_ref()
                .expect("journal is Some only when config.journal is (assemble_core)")
                .snapshot_every
        {
            self.write_snap(now_ms);
        }
    }

    /// **The RESOLVED route key a write-ahead journal record must carry** (§9 item 12), or `None`
    /// when that engine IS the payload venue's sole/default account.
    ///
    /// # Why the journal records it at all
    ///
    /// The write-ahead records (`append_minted_submit`, `append_margin_call_liquidate`) carry an
    /// `OrderRequest` with a VENUE and no account. Replay re-applies them through the same routing
    /// path, so on a multi-account core a replay would RE-MAKE the routing decision from a venue
    /// string instead of REPRODUCING the one the live run made — and now that Stage 1 refuses an
    /// account-less risk-increasing intent, it would refuse rather than misroute, which breaks
    /// replay determinism instead of a book. Either way the durable fact has to be on the record.
    ///
    /// ⚠ **Consumed by the boot restore's refold only** (`crate::replay`'s `refold_records`, which lowers a
    /// `MarginCallLiquidate` as `Command::OrderOn`); the two offline verifiers (`replay_offline`,
    /// `restore_from_journal`) still refuse a multi-engine base (`JournalReplayError::Unsupported`), so
    /// there is no multi-account verification for a stored key to steer. `None` is the venue's
    /// default account, which names the engine only on a core with one account per venue: the
    /// write-ahead records a replay RE-APPLIES (`StrategySubmit`, `OrderEmulationFire`) carry
    /// [`Self::journal_replay_route_key`] instead, which is `Some` for every engine of a core with
    /// several.
    ///
    /// # ⚠ `None` for the default account, so a single-account box's journal BYTES do not move
    ///
    /// Exactly `vike_execution::ReconcileReports::route_key`'s shape, and for the reason its own doc
    /// gives: *"keeping the absent field OFF the wire is what makes a single-account box's journal
    /// bytes identical to the ones written before this field existed."* `None` also allocates
    /// nothing on that box, which is every box in production.
    ///
    /// The ACCOUNT's key ([`Self::account_key`]), never a placeholder's own `<key>#stopped`: a replay must resolve
    /// the record to the account it was for, which a replay core runs no engine of, and refuse it there as live
    /// lowered it onto nothing (decision 0305's ruling 3).
    ///
    /// How often: once per bracket or order list lowered and once per margin-call or budget flatten order, in a
    /// backtest and live, and once per minted submit a journaling core writes; never for a plain order on a core that
    /// journals nothing.
    pub(crate) fn journal_route_key(
        &self,
        engine_index: usize,
        payload_venue: vike_model::Venue,
    ) -> Option<AccountRef> {
        let rk = self.account_key(engine_index);
        // the payload's venue's DEFAULT account writes no key (the bytes a single-account box always wrote)
        (!rk.is_default() || rk.venue != payload_venue).then_some(rk)
    }

    /// **The route key a WRITE-AHEAD record of an order that lowers by an ENGINE (not by the payload's venue)
    /// must carry**, so a replay can lower it onto the same engine: `Some(key)` when `engine_index`'s engine is a
    /// labelled account (its key is not its venue) or this core holds two engines of one exchange (the
    /// payload's venue then names the default account or is refused as ambiguous), else `None`. The
    /// producer for `StrategySubmit` and `OrderEmulationFire`; [`Self::journal_route_key`] is the
    /// observation records' (`None` there means the venue's default account, which is not enough to
    /// replay by: a record that is RE-APPLIED must name the engine on a core with several).
    ///
    /// `None` on every single-account box, which writes the bytes it always did; a key is a 16-byte copy
    /// written as its word, never a `String`. The replay half is `crate::replay`'s `refold_records`
    /// (`Command::OrderOn`).
    ///
    /// The ACCOUNT's key, as [`Self::journal_route_key`]'s: a halted mount's cancel on a placeholder names the account
    /// that did not start, so a refold binds no other account's mount to it.
    ///
    /// How often: once per strategy intent, per fired conditional and per rebalance a journaling core journals; never
    /// on a history core (it writes no journal).
    pub(crate) fn journal_replay_route_key(&self, engine_index: usize) -> Option<AccountRef> {
        let (key, venue) = (self.account_key(engine_index), self.engine(engine_index).venue);
        (self.rare & RARE_MULTI_ACCOUNT != 0 || !key.is_default() || key.venue != venue)
            .then_some(key)
    }
}
