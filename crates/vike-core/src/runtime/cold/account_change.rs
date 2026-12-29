//! The cold arm that APPENDS an engine to a RUNNING core (decision 0169, slice S1) or STOPS one (slice
//! S2): an account that became active, or inactive, while the process runs. A stop never removes an
//! engine: phase one cancels the account's own orders, tombstones the index
//! (`CoreCold::retired_engines`) and lists the account NOT RUNNING (`stop_engine_hot`); phase two, sent
//! once the venue has answered those cancels, begins the detach of its client (`detach_engine_hot`).
//!
//! The single-writer fold is the only mutator of the engine list, so the change arrives as an
//! `Ingest::Accounts` message ([`vike_execution::AccountChange`]) and is applied BETWEEN two messages: after
//! the one before it folded and before the next, which is the only place an append can be atomic
//! for the events queued behind it (the new account's own event lane is released only after this
//! message is queued, so its first event folds after the engine exists). It is never journaled: the
//! `Snapshot` written at the end of it is what carries the new engine into the journal.
//!
//! What an append keeps true, each a line below:
//!
//! * **An engine's index is its attribution key for ever.** It goes at the END of `extra_engines`;
//!   nothing is moved, reused or compacted.
//! * **Config, not state, is imposed as `spawn_core_multi` imposes it** on every extra engine
//!   (equity seed, the one price config, the mark staleness windows, applied-fill capture).
//! * **The risk state follows the set** (decision 0169 item 8): an engine added while the core is
//!   `Reducing` or `Halted` starts in that state, and the drawdown latch's peak rises by the seed
//!   (the capital base grew by it; an addition is not a new high, so a curve already in drawdown
//!   stays in it), less the seed of the book a restart held for the account, which was already in the
//!   base (`late_join.rs`'s `HeldCurve`).
//! * **`multi_account` is recomputed from the engines**, the same way assembly computes it, because
//!   a venue that gains a second account turns on the mark mirror and the ambiguity gate.
//!
//! **An engine can be APPENDED to a running core** (decision 0169, slice S1; what an append keeps true is listed
//! above): `Ingest::Accounts` (vike-execution, `AccountChange::AddEngine`) is a cold control variant,
//! boxed, added at the END of the enum (no older variant's tag moved; later variants follow it), `#[serde(skip)]` and never journaled, applied BETWEEN two messages, never deferred to the drain
//! boundary (the new account's own events are queued behind the add). The engine travels as `Box<dyn Any + Send>` and the
//! core downcasts it through `CoreCold::engine_door`, a function pointer `spawn_core_multi` stores (the one place
//! `C: 'static` is known; the synchronous test core has none and refuses a parcel). It starts no looser than the NODE's trading state
//! (`CoreCold::node_floor`, never another engine's own; a book the boot held for it may bring a stricter state back,
//! `restore_joining_engine`), moves the high-water mark of ITS engine's currency group by the seed (`shift_curve_peak`, as
//! `vike_risk::drawdown::peak_on_join` rules: the first real account of a paper group forgets the peak, a paper one joining a
//! real group keeps it), drops the route key from `CoreConfig::not_running` and writes a `Snapshot` so the journal's latest
//! base names the engine. An engine's index is its attribution key for ever: the list only grows. The suite is
//! `tests/wiring/hot_engine_add.rs`.
//!
//! **An engine is STOPPED, never removed** (decision 0169, slice S2): `AccountChange::StopEngine { not_running }` makes
//! `account_change.rs`'s `stop_engine_hot` (PHASE ONE) cancel THAT account's resting orders (`MassCancel` naming the account, routed
//! at the engine), push its index on `CoreCold::retired_engines` (the tombstones), forget the link dead-man's trade-link window
//! (`DeadManLink::forget_trade_link`; no `Live` comes from a link closed on purpose) and list the account in
//! `CoreConfig::not_running`. The client stays ATTACHED in phase one: a lease closed at once drops the venue's `OrderCanceled` and leaves
//! the cancelled orders `Accepted` in the stopped engine for ever (`crates/vike-tradehub/tests/hop/hop_kill_proofs.rs` holds it). `AccountChange::DetachEngine { route_key }`
//! (PHASE TWO, `detach_engine_hot`), sent by the caller once the account's orders are terminal or a bound has passed, raises the client's
//! NON-blocking `begin_detach` (the lease closes on the link's own thread; the join is never done on the fold) and forgets the dead-man
//! window again. Nothing is rebased: the stopped engine keeps its seed and its PnL in the latch and the published
//! totals (a zero step; an open position stays valued). The cost sits in four places: `engine_index_for_route_key`'s slow path
//! (a live engine of a key beats a stopped one, newest first, and a stopped one stays reachable so its last events never fall
//! through to ANOTHER account), behind one bit, `RARE_RETIRED_ENGINES`, which only a STOP sets (a placeholder is kept apart in
//! `CoreCold::placeholders` and is a stand-in no lookup answers, so a core of placeholders keeps the fast path for its whole
//! life, `tests/runtime_latency.rs`'s `core_hop_beside_a_placeholder`); and `is_retired`, one masked read of `RARE_RETIRED_ENGINES | RARE_PLACEHOLDERS`, past it a `Vec::contains` over each of those two
//! short lists (`is_listed_retired`), in the venue counts of `engines_of_venue`/`accounts_of_venue`
//! (a stopped account is not an account of the exchange, so the survivor's untargeted order is not "ambiguous"), the margin sweep (skips a
//! stopped engine) and the duplicate check of an add (a stopped twin does not count; its seed leaves the base when the account starts
//! again in the same currency group, a stopped PRIMARY's too: S4 takes `CoreConfig::seed_cash` and the peak down by it, so the capital is in the base once).
//! `multi_account` is NOT recomputed on a stop: routing of the survivor's stamped events depends on it. The suite is
//! `tests/wiring/hot_engine_stop.rs`. **S4 adds two cold edits to the stop**: the account's held reconcile divergences
//! (`CoreCold::reconcile_alerts` and their announcement state) are dropped (`account_change.rs`'s `drop_held_reconcile_of`), and a trade-link
//! dead-man window shared with a running account of the same `(venue, symbol)` is kept only while THAT account's own link is disclosed
//! down (`cold/execution_link.rs`'s `execution_link_is_down`), else it is the stopped account's and is forgotten. A MODIFY of a stopped
//! account's order is refused too (`hot/modify.rs`'s `modify_resting`, decision 0305's verb table, `amend`): the stop's cancel may
//! not be answered yet, so the order still rests, and the client is attached only for that cancel. Typed (`AccountStopped`), so a
//! mount hears `ModifyDenied`; a cancel, a cancel batch, a mass cancel and a confirm still reach the stopped client. An ARM and an
//! EXERCISE on a stopped account are refused in the same words (`cold/conditional.rs`'s `arm_conditional_as`, the exercise arm of
//! `hot/routed.rs`). WHICH verbs is `OrderIntent::on_stopped_account`'s table (`Refused`, `Passes`, `AsLowered`), walked by
//! `runtime/tests/account_stop/refused_verbs.rs`'s `the_stopped_account_refusal_fires_for_exactly_the_verbs_its_table_names`.

use super::*;

/// The door the core opens a parcel with: the downcast to the `Engine<C>` this core was
/// spawned over. A function pointer stored on the core by `spawn_core_multi` (the one place `C:
/// 'static` is known), so the fold's `impl` blocks need no new bound. A core built without it (the
/// synchronous test core) refuses every parcel.
///
/// How often: once per account appended to a running core ([`AccountChange::AddEngine`]).
pub(crate) fn engine_of_parcel<C: ExecutionClient + 'static>(
    parcel: Box<dyn std::any::Any + Send>,
) -> Option<Engine<C>> {
    parcel.downcast::<Engine<C>>().ok().map(|engine| *engine)
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Apply one [`AccountChange`]. `now_ms` is the dispatch's single clock read. Cold and out of line, as the
    /// dispatch's other control arms: once per account start or stop, and inlined into `dispatch` its stop path cost
    /// every market message there a register spill (measured, the F0 bench's `core-msg` rows).
    ///
    /// How often: once per `Ingest::Accounts` message: an account's start, stop or detach, mounts added at run
    /// time, a price-source change; never in a backtest.
    #[cold]
    #[inline(never)]
    pub(crate) fn apply_account_change(&mut self, change: AccountChange, now_ms: i64) {
        // A refusal is a note in the ring too, and a note only reaches the published snapshot when the core is
        // dirty: whatever the outcome, publish.
        self.hot.dirty = true;
        match change {
            AccountChange::AddEngine { seed, engine, facts } => {
                self.add_engine_hot(seed, engine, facts, now_ms)
            }
            AccountChange::StopEngine { not_running } => self.stop_engine_hot(not_running, now_ms),
            AccountChange::DetachEngine { route_key } => self.detach_engine_hot(route_key),
            AccountChange::AddMounts { mounts } => self.add_mounts_hot(mounts),
            AccountChange::PriceSource { venue, tier } => {
                set_price_source(self.hot.config.price_only.as_mut(), venue, tier);
                // ...and a held book is judged against the feed it dials now (`late_join.rs`'s `HeldCurve`).
                super::late_join::judge_held_networks(
                    &mut self.cold.awaiting.curves,
                    self.hot.config.price_only.as_ref(),
                );
            }
        }
        // The engine set, a tombstone, a hold, a trade link or a mount's binding moved: a new engine reads its own
        // state as `Restored` (it joined in it) and a stopped one `AccountStopped` (`trading_status.rs`).
        self.refresh_status();
    }

    /// **STOP one account, phase one** (decision 0169, slice S2). The engine stays where it is; what changes,
    /// in this order:
    ///
    /// 1. its resting orders are cancelled, and ONLY its own (`MassCancel` naming the account, routed at the
    ///    engine: the held exits and conditionals it narrows to are this book's too). The client stays
    ///    attached, so the venue's answers to those cancels still fold into the engine;
    /// 2. the engine is tombstoned (`retired_engines`), so a later start of the same key appends a NEW engine
    ///    and the lookups prefer it. A submit that still reaches the engine (its client is attached until the
    ///    detach) is refused by the core with a terminal `ACCOUNT_NOT_RUNNING` reject (`lower_submit`);
    /// 3. the link dead-man forgets this account's trade-link window, or an outage disclosed before the stop
    ///    would expire into a `CancelAllAndHalt` for the venue (no `Live` is coming from a link closed on
    ///    purpose);
    /// 4. the account is listed NOT RUNNING with the caller's reason, and a `Snapshot` names it.
    ///
    /// The session is ended by phase two ([`Self::detach_engine_hot`]), which the caller sends once the
    /// cancels are answered: a lease closed at once would drop the venue's `OrderCanceled` and leave the
    /// cancelled orders `Accepted` in this engine for good.
    ///
    /// **Risk state: nothing is rebased.** The engine keeps its seed and its own PnL in the drawdown latch's
    /// sums and in the published totals, so a stop is a zero step (the curve is bit-identical across it) and
    /// an open position keeps being valued, not pretended gone. A position is never flattened here.
    ///
    /// How often: once per account stopped in a running core.
    fn stop_engine_hot(&mut self, not_running: vike_execution::ArmingNotRunningView, now_ms: i64) {
        let key = not_running.route_key();
        let found = not_running.account_key().and_then(|account| {
            Some((account, self.engine_index_for_route_key(account)?))
                .filter(|&(_, i)| !self.is_retired(i))
        });
        let Some((stopped, position)) = found else {
            tracing::warn!(
                target: "vike_core::core",
                route_key = %key,
                "ACCOUNT STOP ignored: no running engine carries that route key"
            );
            self.say_account(NoteCoreAccount::StopIgnored { account: key });
            return;
        };
        let venue = self.engine(position).venue;
        let account = not_running.account.label().unwrap_or_default();
        self.apply_intent_routed(
            OrderIntent::MassCancel { venue: Some(venue), symbol: None, account: Some(account) },
            now_ms,
            OrderCancelIntent::Unspecified,
            EngineRoute::Engine(position),
        );
        self.cold.retired_engines.with(&mut self.rare, |r| r.push(position));
        // the venue's sole-account engine moved to a newer one of the key, or to none (`runtime/plans.rs`)
        self.move_plans();
        self.cold.account_holds.remove(&position); // its hold goes with the engine (a restart is a NEW engine)
        self.rebuild_admitted_fanout();
        self.rebuild_leg_values(); // a leg may now resolve to another engine
        self.refresh_paper_engines();
        self.forget_stopped_trade_links(position, venue);
        if let Some(account) = not_running.account_key() {
            self.drop_held_reconcile_of(account);
        }
        self.hot.config.not_running.retain(|nr| nr.route_key() != key);
        tracing::warn!(
            target: "vike_core::core",
            %venue,
            route_key = %key,
            index = position,
            reason = %not_running.reason,
            "ACCOUNT STOPPED in the running core: its resting orders were cancelled and new orders \
             for it are refused; every other account is untouched and its position (if any) is \
             left where it is. Its session ends when the detach follows"
        );
        self.say_account(NoteCoreAccount::Stopped {
            account: stopped,
            engine: position,
            reason: not_running.reason.clone(),
        });
        self.hot.config.not_running.push(not_running);
        self.hot.dirty = true;
        if self.cold.journal.is_some() {
            self.write_snap(now_ms);
        }
    }

    /// **STOP one account, phase two**: begin the detach of the stopped engine's client. NON-blocking: the
    /// lease says its goodbye and closes on the link's own thread, and the join (`shutdown`) is never done
    /// here, on the fold, where it would stall every other account. A submit that still reaches the client
    /// afterwards gets the client's terminal `OrderRejected`, so no order vanishes. The window the link
    /// dead-man forgot at phase one is forgotten again: a link that dropped in between opened a new one, and
    /// a link closed on purpose never says `Live`.
    ///
    /// How often: once per stopped account's detach (phase two).
    fn detach_engine_hot(&mut self, route_key: AccountRef) {
        let Some(position) = (0..=self.hot.extra_engines.len())
            .rev()
            .find(|&i| self.is_retired(i) && self.engine(i).route_key == route_key)
        else {
            tracing::warn!(
                target: "vike_core::core",
                %route_key,
                "ACCOUNT DETACH ignored: no stopped engine carries that route key"
            );
            self.say_account(NoteCoreAccount::DetachIgnored { account: route_key });
            return;
        };
        let venue = self.engine(position).venue;
        self.engine_mut(position).begin_shutdown();
        self.forget_stopped_trade_links(position, venue);
        // The gate belongs to the KEY: a newer running engine of it keeps its own.
        if self.engine_index_for_route_key(route_key).is_some_and(|i| self.is_retired(i)) {
            self.cold.trade_link.remove(&route_key);
        }
        tracing::warn!(
            target: "vike_core::core",
            %venue,
            %route_key,
            index = position,
            "ACCOUNT DETACHED: the stopped account's client is detaching, its lease closes"
        );
        self.say_account(NoteCoreAccount::Detached { account: route_key, engine: position });
    }

    /// Close the link dead-man's trade-link windows of the symbols engine `position` traded. Two accounts that
    /// trade one `(venue, symbol)` share ONE trade-link window, so a window is kept only while a RUNNING
    /// account of that key has its own link disclosed down (its `Live` will close it); when every other
    /// account on the key is up, the window can only have been opened by the account that was stopped, and no
    /// `Live` will ever come for a link closed on purpose.
    ///
    /// How often: once per account's stop and once per its detach.
    fn forget_stopped_trade_links(&mut self, index: usize, venue: vike_model::Venue) {
        let stopped = self.engine(index);
        let symbols: Vec<vike_marketdata::Symbol> = std::iter::once(stopped.symbol)
            .chain(stopped.extra_symbols().iter().copied())
            .collect();
        let owned: Vec<bool> = symbols
            .iter()
            .map(|s| {
                (0..=self.hot.extra_engines.len()).any(|i| {
                    let e = self.engine(i);
                    i != index
                        && !self.is_retired(i)
                        && e.venue == venue
                        && (e.symbol == *s || e.extra_symbols().contains(s))
                        && self.execution_link_is_down(e.route_key)
                })
            })
            .collect();
        if let Some(ldm) = self.cold.link_deadman.as_mut() {
            for (symbol, owned) in symbols.iter().zip(owned) {
                if !owned {
                    ldm.forget_trade_link(venue, *symbol);
                }
            }
        }
    }

    /// Drop the held reconcile divergences of the stopped account `route_key` and their announcement state: its
    /// engine takes no more passes, so nothing would ever clear them, and an operator confirm would fold the
    /// venue's side into a book that is shut. A later start of the same account is a new engine whose first
    /// pass raises what the venue still shows, as news.
    ///
    /// How often: once per account stopped in a running core.
    fn drop_held_reconcile_of(&mut self, route_key: AccountRef) {
        let identities: Vec<_> = self
            .cold
            .reconcile_alerts
            .values()
            .filter(|held| held.route_key == route_key)
            .map(|held| held.identity.clone())
            .collect();
        self.cold.reconcile_pass.remove(&route_key);
        // ...and what was said of its unprotected positions: no pass will clear it now.
        self.cold.reconcile_announce.naked.forget(route_key);
        if identities.is_empty() {
            return;
        }
        for identity in &identities {
            self.cold.reconcile_announce.forget(identity);
        }
        self.cold.reconcile_alerts.retain(|_, held| held.route_key != route_key);
        tracing::warn!(
            target: "vike_core::core",
            route_key = %route_key,
            dropped = identities.len(),
            "ACCOUNT STOPPED: its held reconcile divergences were dropped (nothing would clear them now)"
        );
        self.say_account(NoteCoreAccount::StoppedReconcileDropped {
            account: route_key,
            dropped: identities.len(),
        });
    }

    /// **The mounts `slots` that waited on a placeholder take none of a tier-refused book** (the boot's rule,
    /// `assemble_core`'s tier-refused block): their ledger, budget latch, loss base and closed trades were slices of
    /// the other tier's book, and beside the joined engine's empty one they would make a mount hold a position the
    /// account does not.
    ///
    /// How often: once per account that joins a running core with a restored book refused for its tier.
    fn forget_rebound_ledgers(&mut self, slots: &[usize], now_ms: i64) {
        for &slot in slots {
            self.hot.mount_latched[slot] = false;
            self.cold.mount_loss_base[slot] = 0.0;
        }
        let mut notes = Vec::new();
        forget_refused_mount_ledgers(
            slots,
            &self.hot.mount_ids,
            &mut self.hot.mount_attribution,
            self.cold.order_owners.get_mut(),
            now_ms,
            &mut notes,
        );
        for &slot in slots {
            self.restore_closed_trades(slot, now_ms); // from the ledger just emptied: none
        }
        for n in notes {
            self.ring(n);
        }
    }

    /// Append the parcel's engine. A refusal is a note in the recent-events ring and a log line, never
    /// a panic: a running core keeps trading through a bad request, and the engine it refuses is
    /// shut down so its venue session does not outlive the refusal.
    ///
    /// `facts` are the start's trading-status facts (`AccountChange::AddEngine`'s), folded right behind the append and
    /// BEFORE the mounts that waited on the account's placeholder are rebound to it: the status a refresh reads at the
    /// rebind already holds them, so no dispatch, publish or gate read sees such a mount `Active` in between.
    ///
    /// `#[inline(never)]`: its one caller is the `Ingest::Accounts` arm of `dispatch`, so it was inlined
    /// into the fold's hottest function, and the currency-group lines this change added to it grew
    /// `dispatch` (`nm -S`: +252 B with no source change there) for a path that runs once per account
    /// start. Cold, off the fold. Measured with the attribute (`nm -S` on the `runtime_latency` release
    /// binary, `CoreThread<SubmitProbe>::dispatch`): 63,150 B on the release this was merged into, 57,732 B
    /// here, with `add_engine_hot` a 7,207 B symbol of its own: the fold's function is 5.4 KB SMALLER than
    /// before any of this, not larger.
    ///
    /// How often: once per account appended to a running core.
    #[inline(never)]
    fn add_engine_hot(
        &mut self,
        seed: f64,
        parcel: Box<dyn std::any::Any + Send>,
        facts: Vec<vike_execution::TradingStatusFact>,
        now_ms: i64,
    ) {
        let Some(open) = self.cold.engine_door else {
            self.say_account(NoteCoreAccount::AddRefusedNoDoor);
            return;
        };
        let Some(mut engine) = open(parcel) else {
            self.say_account(NoteCoreAccount::AddRefusedParcel);
            return;
        };
        let route_key = engine.route_key;
        if self.engine_index_for_route_key(route_key).is_some_and(|i| !self.is_retired(i)) {
            // Two RUNNING engines with one route key would make one unreachable. (A STOPPED engine of
            // the key does not count: the account starting again appends a new one, decision 0169 item 7.)
            tracing::error!(
                target: "vike_core::core",
                %route_key,
                "ACCOUNT ADD refused: this core already runs an engine for that account"
            );
            self.say_account(NoteCoreAccount::AddRefusedRunning { account: route_key });
            engine.begin_shutdown();
            engine.shutdown();
            return;
        }
        // Config-not-state, exactly as `spawn_core_multi` and `assemble_core` impose it on an extra.
        engine.equity_seed = seed;
        engine.price_config = self.hot.config.price_config;
        engine.account.set_mark_staleness_ms(self.hot.config.mark_staleness_ms);
        engine.account.set_reconcile_staleness_ms(self.hot.config.reconcile_mark_staleness_ms);
        if let Some(lookback_ms) = self.hot.config.reconcile_lookback_ms {
            engine.size_fill_window(lookback_ms);
        }
        // a waiting mount trades its venue too: its own order's stream fill reaches its pending row
        // (`CoreThread::fold_unbound_fill`); so does a stopped strategy's parked share (`CoreThread::fill_without_mount`)
        let live = self.hot.mounts.iter().flatten().map(|m| &**m);
        let parked = self.cold.awaiting_strategy.iter().map(|(_, m)| m);
        engine.collect_applied_fills =
            live.chain(parked).chain(&self.cold.awaiting_account).any(|m| {
                m.venue == engine.venue
                    || m.symbols.iter().any(|leg| leg.venue == Some(engine.venue))
            }) || super::mount_policy::share_parked_venues(&self.cold.pending_owners)
                .contains(&engine.venue);
        engine.now_ms = now_ms;
        // Decision 0169 item 8: a hot start never reopens risk the core has closed.
        // The NODE's state (`node_floor`): a primary halted for its own venue's dead link (link dead-man),
        // or held by an account-scoped state, is not a node-wide halt and must not close the new
        // account of another venue.
        let node_state = self.cold.node_floor;
        // While a journal fence halt holds, the account joins at the node's state from BEFORE it, so what its restored book
        // states (a journaled halt among it) is the prior its exit `Snapshot` states; it then joins the halt below.
        let join_state = self.cold.journal_fence_halt.as_ref().map_or(node_state, |f| f.node());
        if join_state != TradingState::Active {
            engine.trading_state = join_state;
        }
        // It reads its keys under the core's one session table, as `assemble_core` shares it, BEFORE its book comes back:
        // the book's keys (its orders', its paper fill ids') were read under that table, as the boot's were.
        engine.share_sessions(self.hot.engine.registry.sessions().clone());
        // An account the boot held a journaled book for (its venue was not connected then) gets it back now, as the boot
        // would have (`late_join.rs`); its held arms follow once the engine has its index, below.
        let (tier_refused, chain_ends) = self.restore_joining_engine(&mut engine);
        let fence_prior = self.cold.journal_fence_halt.is_some().then_some(engine.trading_state);
        if engine.trading_state.strictness() < node_state.strictness() {
            engine.trading_state = node_state;
        }
        // The account STARTING AGAIN: its stopped engine keeps its own PnL in the sums (it is still a fact), but
        // its seed is the capital base this engine now re-states, so it is moved out of the base and out of
        // the peak with it (a restart is neither a new high nor a drawdown). The stopped PRIMARY's seed is
        // `CoreConfig::seed_cash`, not an entry of the list, and is taken out the same way: left in, the
        // account's capital would be counted twice for the rest of the process.
        // Each seed moves the peak of ITS engine's currency group (`shift_curve_peak`): the latch's first slot for an
        // engine in the primary's currency, every node today.
        //
        // ⚠ ONLY when the successor joins the tombstone's group. A successor in ANOTHER group (the account's
        // currency was told differently on this start) does not re-state the old group's capital, so taking
        // the seed out would leave that group with a zero base while the tombstone's PnL still counts in it:
        // the latch would disarm that group and stop judging the loss. The seed stays, with its peak.
        //
        // ⚠ A seed moves the peak only when it is IN the curve (`CoreThread::counts_in_curve`, decision 0285's amendment
        // of 2026-11-16): a paper engine's is not, in a group that holds a demo or live engine. The first demo or live
        // engine to join a group of paper engines alone turns the group's curve into its own, so the paper peak is no
        // peak of it: the peak is taken again at the next sweep instead.
        let new_currency = engine.ledger_currency_key();
        let new_real = engine.stated_tier() != Some(vike_model::AccountTier::Paper);
        let group_real = self.group_has_real(new_currency);
        // The account's BOOK the restart held for this join (`late_join.rs`'s `HeldCurve`) stood in its group's curve as
        // its capital and its PnL (decision 0305's amendment of 2026-12-12). The book is on this engine now (above), which
        // re-states both: the held seed leaves the base and the peak as the engine's goes in below, so neither moves, and
        // the held PnL gives way to the engine's own (the same book). `group_real` was read with the book in it: a real
        // book already made the group a real one, so its peak is no paper peak to take again. A book the join refused or
        // skipped leaves too: the curve is then what the boot would have built had the account started.
        if let Some(at) = self.cold.awaiting.curves.iter().position(|h| h.account == route_key) {
            let held = self.cold.awaiting.curves.remove(at);
            if vike_risk::drawdown::in_curve(&held.member(), self.group_has_real(held.currency)) {
                self.shift_curve_peak(held.currency, -held.seed);
            }
        }
        for i in 0..self.hot.extra_engines.len() {
            if self.is_retired(i + 1)
                && self.hot.extra_engines[i].1.route_key == route_key
                && !self.hot.extra_engines[i].1.stand_in
                && self.hot.extra_engines[i].1.ledger_currency_key() == new_currency
            {
                let counted = self.counts_in_curve(i + 1);
                let old_seed = std::mem::take(&mut self.hot.extra_engines[i].0);
                if counted {
                    self.shift_curve_peak(new_currency, -old_seed);
                }
            }
        }
        if self.is_retired(0)
            && self.hot.engine.route_key == route_key
            && !self.hot.engine.stand_in
            && self.hot.engine.ledger_currency_key() == new_currency
        {
            let counted = self.counts_in_curve(0);
            let old_seed = std::mem::take(&mut self.hot.config.seed_cash);
            if counted {
                self.shift_curve_peak(new_currency, -old_seed);
            }
        }
        match vike_risk::drawdown::peak_on_join(new_real, group_real) {
            vike_risk::drawdown::PeakMove::Forget => self.forget_curve_peak(new_currency),
            // The capital base grows by the seed; so does the peak (an addition is not a new high).
            vike_risk::drawdown::PeakMove::Shift => self.shift_curve_peak(new_currency, seed),
            vike_risk::drawdown::PeakMove::Keep => {}
        }
        let venue = engine.venue;
        let index = self.hot.extra_engines.len() + 1;
        // An account in a currency group no engine the core holds is in makes the node a several-currency
        // one for good (engines never leave): said here, each time a NEW group appears.
        let new_group = new_currency != self.hot.engine.ledger_currency_key()
            && (1..=self.hot.extra_engines.len()).all(|i| {
                self.is_placeholder(i) || self.engine(i).ledger_currency_key() != new_currency
            });
        // Its minting plan, at its routing index, built once here as `assemble_core` builds the others.
        self.hot
            .order_client_id_plans
            .push(super::assemble::order_client_id_plan_of(&engine, &self.hot.order_client_id_gen));
        // The added engine waits on the journal before a send (decision 0279), as every engine
        // assembly built does.
        engine.send_fence = self.journal_send_fence();
        self.hot.extra_engines.push((seed, engine));
        // ...and the ended members of its restored book's modify chains, under that index
        if !chain_ends.is_empty() {
            self.cold.restored_chain_ends.with(&mut self.rare, |t| t.push((index, chain_ends)));
        }
        if let (Some(fence), Some(prior)) = (self.cold.journal_fence_halt.get_mut(), fence_prior) {
            fence.raise_engine(index, prior);
        }
        if new_group {
            self.cold.ledger_mixed = true;
            self.report_currency_groups();
        }
        // A venue the link dead-man holds halted halts its new account too (the account joins the
        // halt, and is released with the rest when the venue's links are up).
        if self.cold.link_deadman.as_ref().is_some_and(|ldm| ldm.is_venue_halted(venue)) {
            let prior = self.engine(index).trading_state;
            if let Some(ldm) = self.cold.link_deadman.as_mut() {
                ldm.record_halt(venue, index, prior);
            }
            self.engine_mut(index).trading_state = TradingState::Halted;
        }
        // The start's facts, on the engine that now runs under the key, before any mount is rebound below.
        for fact in facts {
            self.note_trading_status_fact(fact);
        }
        self.rebuild_admitted_fanout();
        self.refresh_paper_engines();
        // A lane twin started after the core did shares its parent's ceiling from the next tick on.
        self.arm_exposure_pair_timer(now_ms);
        // A strategy MOUNTED on the account was bound, at assemble, to the engine that has just been stopped, or to
        // the account's placeholder when it did not start (`spawn.rs`'s `not_running_placeholder`, decision 0305's
        // ruling 3): it follows the account to the new one (else every order it sends is refused and it never sees
        // the new engine's events).
        let mut rebound: Vec<usize> = Vec::new();
        for m in 0..self.hot.mount_engine.len() {
            let bound = self.hot.mount_engine[m];
            if self.is_retired(bound) && self.account_key(bound) == route_key {
                self.hot.mount_engine[m] = index;
                rebound.push(m);
            }
        }
        set_rare_flag(
            &mut self.rare,
            RARE_MULTI_ACCOUNT,
            assemble::shares_a_venue(assemble::account_venues(
                &self.hot.engine,
                &self.hot.extra_engines,
            )),
        );
        // the engine set, the rebound mounts' engine and `multi_account` are planned (`runtime/plans.rs`)
        self.move_plans();
        // a rebound mount's own grid is its new engine's (`grid_moved`)
        self.grid_moved();
        // After the rebinding above: a declared leg may now resolve to the new engine.
        self.rebuild_leg_values();
        // …and the conditionals the boot held for this account, onto this engine, and the rows its restored orders
        // are owed (`late_join.rs`).
        self.rearm_joining(index, route_key, venue, tier_refused);
        self.restore_awaiting_rows(index, route_key);
        // …and, on a PAPER book, which no pass ever judges, its restored orders settled now as the boot settles them:
        // rested again, or gone (`boot_restore.rs`'s `restored_paper_orders_gone_at_boot`)
        self.restored_paper_orders_gone_at_boot(|engine, _, _| engine == index);
        // …and the moves a restart cut that waited for this account (`cold/modify.rs`'s `restore_modifies`).
        self.resume_pending_modifies();
        // A mount that waited on the placeholder holds the ledger the boot gave it: a book refused for its tier takes
        // that ledger with it, as the boot's rule does (`assemble_core`'s tier-refused block).
        if tier_refused {
            self.forget_rebound_ledgers(&rebound, now_ms);
        }
        // The account runs now: an order addressed to it is no longer refused as NOT RUNNING.
        self.hot.config.not_running.retain(|nr| nr.account_key() != Some(route_key));
        if let Some(message) = vike_model::accounts::account_ambiguity::ambiguity_warning(
            &vike_model::accounts::account_ambiguity::ambiguous_venues(
                std::iter::once((self.hot.engine.venue, self.hot.engine.route_key))
                    .chain(self.hot.extra_engines.iter().map(|(_, e)| (e.venue, e.route_key))),
            ),
        ) {
            tracing::warn!(target: "vike_core::core", "{message}");
        }
        tracing::warn!(
            target: "vike_core::core",
            %venue,
            %route_key,
            index,
            mounts = rebound.len(),
            "ACCOUNT STARTED in the running core: its engine was appended (index {index}) and the {} strategy \
             mount(s) bound to the account follow it; every other account's engine, orders and positions are \
             untouched",
            rebound.len()
        );
        self.say_account(NoteCoreAccount::Started {
            account: route_key,
            engine: index,
            mounts: rebound.len(),
        });
        self.hot.dirty = true;
        // The journal's latest Snapshot must name the new engine before any record refers to it.
        if self.cold.journal.is_some() {
            self.write_snap(now_ms);
        }
        // …and the mounts whose strategy arrived while this account did not run mount on it now.
        let (waiting, rest): (Vec<Mount>, Vec<Mount>) =
            std::mem::take(&mut self.cold.awaiting_account)
                .into_iter()
                .partition(|m| mount_account(m.venue, m.account) == route_key);
        self.cold.awaiting_account = rest;
        if !waiting.is_empty() {
            self.add_mounts_hot(Box::new(waiting));
        }
    }
}

/// **`venue`'s price-only feed now dials `tier`'s network** ([`AccountChange::PriceSource`], decision 0314): the
/// clock's risk sweeps judge an engine of `venue` against that network from the next sweep on
/// (`PriceOnlyConfig::price_source`). A core with no price-only config has no row to move: nothing changes.
///
/// ⚠ A free function, not a `CoreThread<C>` method: it reads no client, and as a method it was compiled again into every
/// crate that builds a core, where that copy alone moved what LLVM made of the bench's `dispatch_order_events` (+4
/// instructions an order event) and inlined the simulator's grid read into tactics' `on_fill` (+1000 a 100-symbol step).
///
/// How often: once per price-source change ([`AccountChange::PriceSource`]).
fn set_price_source(
    price_only: Option<&mut PriceOnlyConfig>,
    venue: vike_model::Venue,
    tier: vike_model::AccountTier,
) {
    let Some(price_only) = price_only else { return };
    tracing::warn!(
        target: "vike_core::runtime::account_change",
        venue = venue.word(),
        ?tier,
        "the price-only feed of {venue} now dials the {tier} network: its engines are judged against it"
    );
    price_only.price_source.insert(venue, tier);
}
