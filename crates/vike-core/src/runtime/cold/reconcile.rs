//! COLD: a usual run reaches none of it (a reconcile pass, an operator's confirm); kept whole: no split without an F0.
//! Fold-thread half of reconcile: `reconcile_reports` (reports in, compute on the fold) and the operator's
//! `confirm_reconcile`.
//!
//! `reconcile_reports` runs one pass in this order, after the restore hook
//! (`crates/vike-core/src/runtime/cold/restore.rs`'s module doc): `reconcile_compute` (`&self`: the diff, the balance
//! verdict, the persistence filter and `resolve`; no borrow escapes it), then the own-fill booking and the balance
//! adoptions (`book_own_fills_filled_while_down`, `adopt_a_pure_balance_increase`, `adopt_cash_the_book_left_out`),
//! then `apply_reconcile_balance` (the balance writes and the folded-crossing ring note), then the event fold
//! (`fold_reconciled`), then `hold_reconcile_alerts` (the announcer and the held-alert store). ⚠ On a pass that
//! writes the VENUE's whole cash figure (the first sync, or the seed with `reconcile_balance` off) the event fold runs
//! BEFORE `apply_reconcile_balance`: the figure already holds those fills' commission and PnL, and folded after it
//! they count twice (a roll writes the local figure and keeps the fold after it). `BalancePlan` (Copy fields, no
//! borrow) is the handoff from `reconcile_compute` to `apply_reconcile_balance`, which the adoptions between them
//! amend. The pass also REPLACES `Engine::venue_reported_positions` (the evidence the pre-trade gate's reduce-only
//! exemption reads).
//!
//! `hold_reconcile_alerts` is the announcer's one `observe` caller (`hold_nothing_to_reduce` and
//! `hold_unproven_fills` add one identity each through `raise`) and must stay in this file
//! (`crates/vike-core/CLAUDE.md`'s "What breaks when you MOVE a file here").
//!
//! Pinned: a balance crossing under a folding policy leaves exactly one `absorbed` ring note
//! (`tests/recon/reconcile_balance_crossing.rs`). Its held counterpart (a policy that HOLDS the drift leaves no
//! note), the instance-origin stamp (taken from the core's own order client id generator, never from configuration:
//! configuration there turns the replay fence into a `HashMismatch`), the re-raise of a held divergence and the
//! replay of a journaled pass are pinned by `tests/recon/reconcile_pass_branches.rs` and
//! `tests/journal/reconcile_replay.rs`. The log lines (the refusal `error!`, the crossing `warn!`) can only be
//! asserted white-box, with `#[traced_test]` in `runtime/tests/recon_held/log_lines.rs`: a log line is captured on
//! the test's own thread only.
//!
//! `confirm_reconcile` is the fold half of the operator's `trade reconcile confirm`: it folds a row's
//! `proposed_events`, and for an `OrphanLocalPosition` row (`ReconcileHeldAlert::orphan_position`) it calls
//! `drop_orphan_position`, which books ONE closing `Fill` at the local position's own `average_price` (zero PnL, no
//! commission, a `0.0` in `closed_pnls`) sized to the gap to the venue's figure (the whole position, or the
//! difference a spot wallet still holds), and refuses when the qty is no longer the one the pass saw, the average
//! price is unusable or the engine refused the fill (`RefusalCoreOrphanDrop`). ⚠ A priced held `PositionDrift` /
//! `PositionOnlyExternal` resizes the book its pass compared to the venue's figure and nets NO missed fill held
//! beside it (`vike_execution::recon::resolve_scoped`'s held arm: netted, a confirm of the row alone landed on
//! `venue - fills`, a BUY onto a venue short), and its confirm refuses the same way once the book moved
//! (`ReconcileHeldAlert::resize_from`).
//!
//! **`hold_nothing_to_reduce` is the unreconciled venue's witness (decision 0200; its doc is the contract).** An
//! `OrderRejected` carrying `RejectCause::NothingToReduce` (a venue's own refusal; its bridge's page names the
//! producer) is PARKED by the engine (`Engine::take_nothing_to_reduce`) and held here, from the
//! `TimerKind::StuckSweep` arm of `timers.rs`'s `drive_due_timers` (the stuck-order clock, half of
//! `submit_ack_timeout` (15 s at its 30 s default); a core without `submit_ack_timeout` parks and raises nothing), as
//! ONE `OrphanLocalPosition` per held bucket, the same `position:{symbol}:{side}` identity a pass files.
//! ⚠ **It HOLDS and writes nothing, under every policy**: the operator's `confirm_reconcile` is the only write (the
//! zero-PnL `drop_orphan_position`). The announcer is told through `ReconcileHeldAnnouncer::raise` (add ONE
//! identity), never `observe`, which would report the account's other held rows cleared. Suite:
//! `runtime/tests/nothing_to_reduce.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Fold-thread half of the reconcile driver: reports in, compute on the fold. The reconcile MANAGER thread
    /// (`vike_tradehub_core::ReconcileManager`) did the blocking fetch OFF this thread and enqueued the raw reports
    /// as [`Command::ReconcileReports`]. Here, on the single writer, the pass reads THIS engine's own
    /// [`Engine::local_view`] (same thread: no cross-thread read of local state, no staleness window), runs the pure
    /// diff and resolve (`vike_execution::recon::diff_scoped` and `resolve_scoped`, in `reconcile_compute`) and folds
    /// each synthesized event through the bus real venue events use ([`Self::publish_reconciled`]). An OCCASIONAL
    /// command (startup, then the interval cadence), never the per-message hot fold.
    ///
    /// `recon.snapshot` is never applied. `resolve` leaves its positions and orders empty (position state comes from
    /// the synthesized FILL events), and `Engine::apply_snapshot`'s order reap ends any live local order absent from
    /// `snapshot.open_orders` (`crates/vike-execution/tests/recon/reconcile_reap.rs`), so applying it would cancel
    /// EVERY live order on this venue. The venue's cash ([`vike_execution::recon::ReconcileClient::fetch_balance`]) is
    /// written onto the `Account` directly, in `apply_reconcile_balance`: the narrowest path that updates cash
    /// without touching positions or the order registry. `recon.snapshot.balance` records the figure and nothing
    /// applies it.
    ///
    /// ⚠ **On the DIFFED path (`flags.reconcile_balance` on) that seed adopts nothing.** Two writes remain, neither an
    /// adoption of a venue number this daemon cannot explain: the FIRST SYNC (an account with no venue-anchored
    /// baseline, the cold-start adopt) and the ROLL-FORWARD (the local figure with this daemon's own realized PnL
    /// folded in, which the diff and equity are both invariant under: `Account::realized_since_balance_sync` reads
    /// the same PnL from the same anchor). A sub-tolerance venue move is neither absorbed nor written: this pass's
    /// anchor does not move onto the venue's figure. Beyond the band it becomes a `BalanceDrift` like any other
    /// divergence. `apply_reconcile_balance` spells both writes out; `vike_execution::recon::ReconcileBalanceCheck`
    /// carries the algebra.
    ///
    /// ⚠ **What that buys a DEPLOYMENT is not stated here, on purpose.** Any such sentence ("the absorption is
    /// bounded", "on venue X this pass is the sole adopter") assumes nothing else writes
    /// `Account::realized_pnl_at_balance_sync` first, and a bridge falsifies it by changing one subscription. Which
    /// venues' private socket receives a live wallet frame (the fold `Account::apply_account_state` performs, which
    /// writes this anchor absolutely) is DERIVED and gated by
    /// `crates/vike-ops/tests/venues/wallet_frame_venues_gate.rs`: read the set there, never restate it here.
    ///
    /// Two other writers depend on no venue: `Engine::apply_snapshot` writes the anchor but no runtime path calls it
    /// (tests and the frozen `fixtures/r5/` replay only; `crates/vike-execution/tests/recon/reconcile_policy_pin.rs`
    /// states the same for the reap it guards), and `Account::restore` restores it as `None` (deliberately absent
    /// from `EngineSnapshotAccount`), so the first pass after a process start is an `Adopt`.
    ///
    /// ⚠ The DEFAULT path (the flag off) still adopts every pass: `apply_reconcile_balance` says what protects a
    /// deployment there.
    ///
    /// A canceled order with zero fills that has already left the venue's `openOrders` set produces NO report row, so
    /// this pass cannot observe every terminal transition: the journal cross-check is the closer.
    ///
    /// `recon.events` (the kinds the policy applies) fold at once. Each of `recon.alerts` (the kinds it holds) gets a
    /// monotonic id, is held in `CoreCold::reconcile_alerts` (its `proposed_events` kept for
    /// `Self::confirm_reconcile` to fold later) and is published as `CoreSnapshot.recon.alerts` (built by
    /// `Self::reconcile_block` at the next publish). The ring note is kept too: chronological context in
    /// `recent_events`. A recurring divergence refreshes its held row in place, by its identity (`file_held_alert`),
    /// so a pass adds no row for something already held.
    ///
    /// ⚠ **Routing reads [`ReconcileReports::route`], never `reports.venue`.** On a venue with one account the two
    /// name the same thing, which is why the TYPE has to make the distinction: this one resolution decides which
    /// local view a pass diffs against, which book its synthesized fills fold into and, through the `route_key`
    /// stored on every held alert, which book an operator's confirm folds into later. `venue` keeps the jobs that are
    /// about the exchange: the ring notes and log lines an operator reads, the `(venue, symbol)` coin-delta keys
    /// (whose venue comes off the position REPORT, minted canonically by an adapter) and the venue half of a held
    /// row's identity (`vike_execution::recon::ReconcileHeldId` carries the account beside it).
    ///
    /// How often: never in a backtest; once per reconcile pass delivered for an account
    /// (`Command::ReconcileReports`), live and on the replay of a journaled pass.
    pub(crate) fn reconcile_reports(&mut self, reports: ReconcileReports) {
        // The pass's account (`ReconcileReports::route`: its stamped key, or its venue's sole account), resolved to its
        // engine while the payload is still whole. The venue is typed where the producer made the pass, so nothing here
        // reads a word.
        let account = reports.route();
        let route = self.engine_index_for_route_key(account);
        // How many engines of this EXCHANGE this process runs. Read before the destructure (it needs the payload
        // whole) and used once, by the refusal below; `1` on every single-account core.
        let accounts_of_venue = self.engines_of_venue(reports.venue).len();
        let ReconcileReports {
            venue,
            since,
            mut orders,
            mut fills,
            positions,
            policy,
            balance,
            generate_missing_orders,
            reconcile_balance,
            balance_tol,
            route_key,
            admitted_symbols,
            lists_trigger_orders,
            fetch_started_ms,
            balance_failed,
            balance_read_ms,
        } = reports;
        // When the pass's cash figure was read, on the clock its fills reached the core by (`0`: unknown, the figure holds
        // every fill folded so far): a pass journaled before the read was stamped is ordered by its start, earlier, so a
        // fill between the two is counted the way that reads the lower equity (`Account::anchor_pass_balance`).
        let read_ms = balance_read_ms.or(fetch_started_ms).unwrap_or(0);
        // **CLASS E, THE REFUSAL. A pass that cannot say WHICH account it read is not reported against the venue's
        // default.** `route_key: None` means "`ReconcileReports::venue`'s SOLE account in this process". On a venue
        // this process runs several engines of, that is false, and the engine it resolves to (the default account's) is
        // a GUESS about which book the reports describe: under `hybrid`, `PositionDrift` auto-applies, so it would
        // rewrite the default account's position size onto another account's number and book realized PnL at that
        // account's average price with no operator in front of it.
        //
        // ⚠ **No live producer in this process can reach this arm.** Every leg of a venue this process runs several
        // ENGINES of names itself (`ReconcileLeg::name_accounts_of_shared_venues`, applied where the legs are
        // assembled), so a `None` here is a payload this process did not write: a REPLAYED journal
        // `Command::ReconcileReports` from a build that predates the account fan-out, or from a run when this venue had
        // one account. That is also the one path on which an account can vanish between a pass and its confirm, and
        // refusing is the safe end of it: the pass folds NOTHING, the operator keeps every row already held, and the
        // next live pass re-raises whatever is still true against the right book.
        //
        // ⚠ **True only while the stamp counts the SAME SET this arm does: ENGINES, not legs.**
        // `crates/vike-tradehub-core/src/node/accounts.rs`'s `runnable_accounts_of` mounts an engine for every armed
        // account and pushes a reconcile leg only for the ones that produced a client, so a stamp that counts legs
        // refuses, with two engines and one leg, the surviving account's own pass every interval (that function's doc
        // carries the argument).
        //
        // ⚠ Unreachable on a single-account box: `accounts_of_venue` is 1 there for every venue, whatever the payload
        // carries.
        if route_key.is_none() && accounts_of_venue > 1 {
            tracing::error!(
                target: "vike_core::reconcile",
                venue = %venue,
                accounts = accounts_of_venue,
                orders = orders.len(),
                fills = fills.len(),
                positions = positions.len(),
                "reconcile pass REFUSED: it names no account and this process runs several \
                 accounts of this venue — folding it would diff one book's venue truth against \
                 another book's local view"
            );
            self.say_recon(&NoteCoreRecon::PassRefusedNoAccount {
                venue,
                accounts: accounts_of_venue,
            });
            return;
        }
        // **THE ACCOUNT this pass is about**, resolved ONCE for every job below that names a book and not an exchange:
        // the ring notes, the per-pass line, the held-alert announcer's key, each held alert's stored `route_key` and
        // its announcement IDENTITY. A venue with one account resolves its own venue id here.
        let account_key = account;
        let Some(index) = route else {
            // ⚠ BOTH: the venue and the ACCOUNT. On a box that dropped a labelled account between runs, a REPLAYED
            // pass for that account would otherwise say "no engine for venue binance" on a box that plainly has a
            // binance engine. The pass folds NOTHING: a route key with no engine is skipped, never re-pointed at the
            // venue's default account.
            self.say_recon(&NoteCoreRecon::PassSkippedNoEngine { venue, account: account_key });
            return;
        };
        // A ledger restored from a window of days (`vike_execution::account::fill_window`) cannot judge a fill stamped
        // before its floor, so this pass does not read one (a history endpoint that ignores the start time): it
        // would raise as missing, and `hybrid` would book again, a fill the window left out. A ledger that left
        // nothing out holds no floor and keeps every row.
        let account = &self.engine(index).account;
        fills.retain(|f| !account.before_fill_floor(f.timestamp));
        // A venue-REPORTED per-position coin delta (Deribit `get_positions.delta`) goes into the side map the snapshot
        // publishes, so the greeks tool can fold a perp/future hedge leg via `coin_delta × spot`. Only `Some(delta)`
        // rows upsert; a venue that reports no delta (every venue but Deribit today) leaves the map untouched.
        //
        // ⚠ **DECLARED RESIDUAL: this map is keyed `(venue, symbol)` and is NOT per account.** Two accounts of one
        // exchange holding the same instrument overwrite each other here: the last pass of the interval wins, and the
        // greeks tool folds one account's venue delta for both books. It is NOT fixed here because of the CONSUMER: the
        // reader is `vike_app_core`'s greeks tool, which builds its legs from `CoreSnapshot::positions` and looks each
        // one up by `(p.venue, p.symbol)`, and a `PositionView` carries no account handle, so keying this map per
        // account would make every lookup MISS and silently un-price every hedge leg, which is worse than the
        // collision. Closing it is a change to the POSITION VIEW (a per-account handle on `PositionView`, then this key
        // and that lookup together).
        //
        // What bounds the exposure today: `delta` is `Some` for Deribit alone
        // (`crates/bridges/deribit/src/reconcile/mod.rs`), and it collides only when two Deribit accounts hold the SAME
        // instrument. It moves no book: the map is read-only decoration for a greeks display, never folded.
        for pr in &positions {
            if let Some(d) = pr.delta {
                let key = vike_model::InstrumentKey { venue: pr.venue, symbol: pr.symbol };
                self.cold.reconcile_coin_deltas.insert(key, d);
            }
        }
        // ORDER RESTORE (`restore.rs`'s module doc): the orders a previous session left resting are adopted into THIS
        // engine's registry (or told gone) BEFORE the diff below reads the registry, so an adopted order is a known
        // local order and raises no `UnknownOrder`. Inert unless the core restored entries AND the venue's gate is
        // open. A failed fetch never reaches here (the manager sends no command on an error). A client whose reports
        // name an order by a wire id gets the pass's rows rewritten IN PLACE (`restore.rs`'s translation step), so the
        // diff below reads the same rows the planner did.
        let filled_while_down = self.restore_orders_at_pass(
            index,
            venue,
            account_key,
            &mut orders,
            &mut fills,
            super::restore::ReconcilePassFacts {
                since,
                admitted: admitted_symbols.as_deref(),
                lists_trigger_orders,
            },
        );
        // A restored flatten's take reads its own venue orders off this pass (`cold/closes.rs`'s
        // `takes_read`). Pass cadence; one `is_empty` test while no close is out.
        if !self.cold.takes.is_empty() {
            self.takes_read(index, &orders);
        }
        // the final count of a modify's old order this pass reads ended, off the rows as the restore just named them
        // (`cold/modify.rs`'s `note_modify_final_counts`)
        if self.modifies_open() {
            self.note_modify_final_counts(index, &orders);
        }
        // a replay core judges no restore (its `restored_orders` is empty), so it forgets no chain the live core kept
        if !self.hot.config.replay_core && !self.engine(index).chains().is_empty() {
            self.forget_unowed_chains(index, &orders);
        }
        // The admitted symbols this pass's client was NOT told about (decision 0216): the diff's two
        // local-side sweeps leave their orders and positions alone, as the restore above did.
        // said in words for vike-execution's diff, which reads the reports' text
        let unread_symbols = self.unread_symbols(index, admitted_symbols.as_deref());
        let unread: Vec<String> = unread_symbols.iter().map(ToString::to_string).collect();
        // The engine's quote asset for the synthesized or adopted balance. Read before the `&mut` folds below; with
        // `reconcile_balance` off only the crossing line names it, and that line never fires there.
        let quote_asset = self.engine(index).quote_asset;
        // ⚠ AN INVERSE ENGINE'S LEDGER IS ONE CURRENCY, THE ENGINE'S QUOTE (decision 0170, item 7):
        // the venue's wallet figure is a COIN amount (deribit: BTC), and adopting, rolling or diffing it
        // against a quote ledger would write a coin number into cash or raise a drift of 65,000x. The
        // balance lane sees "the venue reported none" for such an engine; the positions, orders and
        // fills lanes are untouched. (`Account::apply_account_state` withholds the same figure from a
        // venue balance frame.)
        //
        // A LEDGER THAT HOLDS A FOREIGN-QUOTED SYMBOL TAKES THE FIGURE (decision 0183, amended by the
        // owner's ruling of 2026-10-19: "the reconcile balance needs no currency label: it is, by
        // definition, in the account's currency, known by the API, else USD"). Such a ledger is in the
        // ACCOUNT's currency and the engine could only admit the symbol once it was TOLD that currency
        // (`account-currency-unset`), so a venue's account balance IS the ledger's currency and is adopted,
        // rolled and diffed like any other. Withholding it (`balance` carries no asset label) cost an OANDA equity
        // of seed + balance after a restart, and a restored `Authoritative` balance that no pass ever re-adopted
        // (`Account::restore_folded`).
        //
        // ⚠ THIS CORE NAMES NO VENUE. A venue whose figure is NOT the account currency's (IBKR's
        // `fetch_balance` is the MOUNTED contract's `CashBalance` row, `parse_socket_balance`, and a
        // foreign stock settles in its own currency's cash) withholds it ITSELF, in its own
        // `ReconcileClient` (`vike-ibkr`'s `holds_foreign_stock`): the pass then carries no balance, which
        // this lane already reads as "the venue reported none" (no adopt, no roll, no drift).
        // `Account::apply_account_state` still takes only the balance of a frame whose asset IS the
        // account's currency.
        //
        // ⚠ A COIN LEDGER TAKES IT (decision 0258): its money IS the settle coin, the figure the venue's
        // client reports (deribit: `balance + session_rpl`, less what 08:00 settled for a future still open, of
        // the instrument's settlement currency: decision 0258's item 4 and its 2026-11-09 amendment), so it
        // is adopted, rolled and diffed like any other, against a tolerance in the coin: the dollar floor
        // converted at the engine's last JOURNALED fill price (`Account::coin_tolerance`), never at a mark,
        // which this journaled pass may not read.
        let (balance, balance_tol) = {
            let a = &self.engine(index).account;
            let balance = if a.trades_inverse() && a.coin_key().is_none() { None } else { balance };
            (balance, a.coin_tolerance(balance_tol))
        };
        // What this delivered pass can say about the rows already held (`reconcile_pass`'s module doc).
        let cover = reconcile_pass::ReconcilePassCover {
            positions: !positions.is_empty(),
            balance: reconcile_balance && balance.is_some(),
            journal: self.hot.config.journal_view_provider.is_some(),
            // Only a delivered row proves a read: no client states its fill read's scope.
            fills_read: unread_symbols
                .iter()
                .copied()
                .filter(|s| fills.iter().any(|f| f.symbol == *s))
                .collect(),
        };
        // Read before `reconcile_compute` takes the policy by value.
        let adopts_increase = policy.adopt_balance_increase;
        let (mut recon, mut plan, mut streak, policy_folds_fill) = self.reconcile_compute(
            index,
            venue.word(),
            quote_asset,
            &orders,
            &fills,
            &positions,
            policy,
            balance,
            reconcile_balance,
            balance_tol,
            generate_missing_orders,
            &unread,
            &unread_symbols,
            account_key,
            &cover,
            &filled_while_down,
            read_ms,
        );
        let booked_own = self.book_own_fills_filled_while_down(
            index,
            account_key,
            &filled_while_down,
            &mut recon,
        );
        self.adopt_a_pure_balance_increase(
            index,
            account_key,
            &cover,
            &unread_symbols,
            &streak,
            adopts_increase,
            &mut plan,
            &mut recon,
        );
        self.adopt_cash_the_book_left_out(
            index,
            account_key,
            &cover,
            &unread_symbols,
            &streak,
            adopts_increase,
            &mut plan,
            &mut recon,
        );
        if reconcile_balance && balance.is_some() {
            self.engine_mut(index).account.spend_unfolded_cash_pass();
        }
        // The venue's own net position per symbol, REPLACED wholesale every pass, is the pre-trade gate's evidence for
        // a reduce-only close of a position this book has not folded (held by `quarantine`):
        // `Engine::cover_position_size_of_key` reads it (through `venue_cover`) and nothing else does. Hedge buckets
        // sum, as `gate_position_size_of_key` nets them. A symbol the pass did not report drops out, which is the safe
        // direction: no evidence, no exemption.
        let mut venue_positions = std::collections::HashMap::<vike_marketdata::Symbol, f64>::new();
        for p in &positions {
            *venue_positions.entry(p.symbol).or_insert(0.0) += p.qty;
        }
        self.engine_mut(index).venue_reported_positions = venue_positions;
        // A pass that writes the VENUE's cash whole (the first sync, or the seed with `reconcile_balance` off)
        // writes a figure that already holds what this pass's fills paid and earned, so they fold FIRST and the
        // figure, with its realized-PnL anchor, lands on top: folded after it, a fill's commission and PnL count twice. A
        // roll writes the LOCAL figure, which the fold then moves, so it keeps the fold after it.
        let writes_venue_cash =
            if reconcile_balance { plan.seed.is_some() } else { balance.is_some() };
        let n_events = recon.events.len();
        // The fills the cash this account adopted at its first sync already holds (`ReconcilePassMark::cash_holds`).
        let (mut cash_holds, mut position_holds) = self
            .cold
            .reconcile_pass
            .get_mut(&account_key)
            .map(|m| (std::mem::take(&mut m.cash_holds), std::mem::take(&mut m.position_holds)))
            .unwrap_or_default();
        // How many of them the engine APPLIED: a dropped one moves nothing a `Snapshot` holds (the accept of an adopted
        // venue order, which no registry holds, is dropped on every pass that raises that order again).
        let mut applied = 0usize;
        let first = if writes_venue_cash { std::mem::take(&mut recon.events) } else { Vec::new() };
        // The fills this pass folds from the history it read before its figure are in that figure.
        let own_from = self.engine(index).account.fills_noted();
        for event in first {
            let fold = self.fold_reconciled(index, event, &mut cash_holds);
            applied += usize::from(fold == vike_execution::EventBusFold::Applied);
        }
        self.apply_reconcile_balance(
            index,
            venue,
            account_key,
            quote_asset,
            &plan,
            balance,
            reconcile_balance,
            (read_ms, own_from),
            &mut recon,
        );
        // The FIRST SYNC took the venue's figure whole, read after its fill history: a row of that history the book has
        // not folded is in the figure, and a later pass that folds it must not count its commission and PnL again.
        if reconcile_balance && plan.seed.is_some() {
            let account = &self.engine(index).account;
            cash_holds = fills
                .iter()
                .filter(|f| !account.has_folded_fill(&f.trade_id))
                .map(|f| (f.symbol, f.trade_id.clone()))
                .collect();
        }
        // ...and a venue position off the book's size is in it too, paid for, by how far (`ReconcilePassMark::position_holds`).
        let engine = self.engine(index);
        let off_book = |symbol: &vike_marketdata::Symbol| {
            let venue_qty = engine.venue_reported_positions.get(symbol).copied().unwrap_or(0.0);
            (venue_qty - book_net(engine, *symbol)).abs()
        };
        let tolerance = vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
        if reconcile_balance && plan.seed.is_some() {
            position_holds = engine
                .venue_reported_positions
                .keys()
                .map(|s| (*s, off_book(s)))
                .filter(|(_, qty)| *qty > tolerance)
                .collect();
        } else {
            // A symbol this pass did not read has no row, which is no reading of it: its hold stands.
            let external = vike_model::ReconcileDivergenceKind::PositionOnlyExternal;
            for (symbol, qty) in &mut position_holds {
                if reconcile_pass::judges(&cover, &unread_symbols, external, Some(*symbol)) {
                    *qty = qty.min(off_book(symbol));
                }
            }
            position_holds.retain(|(_, qty)| *qty > tolerance);
        }
        for event in std::mem::take(&mut recon.events) {
            let fold = self.fold_reconciled(index, event, &mut cash_holds);
            applied += usize::from(fold == vike_execution::EventBusFold::Applied);
        }
        // A paid long the venue reports below the book (withdrawn, sold by hand, expired) counts no cost as paid until
        // its confirm (`Account::note_paid_shortfall`); one it holds none of (no row, an EMPTY report included, or a flat
        // row) is gone whole, on the premise on which `diff` raised it above (`vike_execution::recon::venue_holds_none`).
        self.engine_mut(index).account.note_paid_shortfall(
            fetch_started_ms.unwrap_or(0),
            &positions,
            &unread,
        );
        // The collateral rate each row the pass read states for its holding; a symbol it did not read keeps its own
        // (`Account::note_collateral_rates`). How often: once per delivered reconcile pass.
        self.engine_mut(index).account.note_collateral_rates(&positions);
        // Mirror the Ingest::Event path: drain any events an in-process client synthesized from
        // the folded fills (real venue clients return None here).
        self.pump_client();
        if booked_own || policy_folds_fill {
            let still = self.drop_what_the_booking_explains(
                index,
                &positions,
                &unread,
                quote_asset,
                (balance, read_ms),
                reconcile_balance,
                balance_tol,
                &mut recon,
            );
            streak.forget_explained(&still, self.hot.engine.registry.sessions(), |kind, symbol| {
                reconcile_pass::judges(&cover, &unread_symbols, kind, symbol)
            });
        }
        let n_alerts = recon.alerts.len();
        let transitions = self.hold_reconcile_alerts(
            venue,
            account_key,
            recon.alerts,
            cover,
            streak,
            unread_symbols,
        );
        // A held position row the venue now holds none of goes, an empty report's too (`reconcile_pass`'s module doc).
        self.prune_gone_position_rows(account_key, &positions, &unread);
        if let Some(mark) = self.cold.reconcile_pass.get_mut(&account_key) {
            mark.cash_holds = cash_holds;
            mark.position_holds = position_holds;
        }
        // A held missed fill the book has since folded, exactly, goes (`reconcile_pass`'s module doc).
        self.clear_folded_missing_fills(index, account_key, &fills);
        // A fill no stamp vouches for (the stream's, or one this pass folded under `hybrid`) is held, never booked.
        self.hold_unproven_fills();
        self.cold.reconcile_last_pass_timestamp = self.hot.engine.now_ms;
        // POSITION WITHOUT STOP (`reconcile_stops.rs`): the pass's own two reports and the core's books,
        // edge-triggered. Pass cadence, after the diff; it folds and holds nothing.
        self.note_positions_without_stop(index, venue, account_key, &orders, &positions);
        // A RESTORED core-held stop waits for the first pass of its account (`core_held.rs`): this one
        // has landed. Pass cadence; one `is_empty` test on a node that restored no such stop.
        if !self.cold.stop_holds.is_empty() {
            self.release_stop_holds(index);
        }
        // …and so does the account's trading status: a first balance owed is over when the balance read did not fail,
        // and the wait after a reconnect too when this pass BEGAN after the recovery (`trading_status.rs`). Pass cadence.
        self.status_pass_landed(index, fetch_started_ms, balance_failed);
        // A restored opening arm waits for the pass that ENDS the first-pass wait (`core_held.rs`'s entry holds): this
        // one, unless its balance read failed. Pass cadence; one `is_empty` test on a node that holds none.
        if !self.cold.stop_holds.is_empty() && !self.first_pass_owed(index) {
            self.release_stop_holds(index);
        }
        // A pass the engine APPLIED an event of is checkpointed, as a paper funding booking is (`funding.rs`), so a crash
        // restore starts after it. A replay core holds no restored order, nor the streak or the held rows of the passes
        // before its base `Snapshot`, so it cannot re-derive this fold from the journaled pass: a divergence this pass
        // confirmed on its second sighting is seen once there, and every later journaled fill would land on another
        // book. Not a journaled `Ingest::Event` of its own: the events fold INSIDE the pass, before a write of the
        // venue's whole cash, and an event journaled after the pass's record would replay after that write and count
        // its cash twice. A booking of our own fills is among them (`booked_own` puts them in `recon.events`). Written
        // LAST, once the mounts heard the pass's fills (`write_snap_after_delivery`): their hooks still run after the
        // whole pass, and the checkpoint holds the mounts' ledgers with the fills the account holds.
        if applied > 0 {
            self.write_snap_after_delivery(self.hot.engine.now_ms);
        }
        // ⚠ A quiet PASS is a STATE too. This line logs a pass that FOLDED events (that changed the book: a fact about
        // this pass, not about the held set, so it is ORed in here and not asked of the announcer) and a pass whose
        // held set CHANGED. A pass that only repeats the previous one is silent: under `quarantine` it said
        // `events=0 alerts=1` a minute apart forever, and at INFO, on a daemon running a `warn` file level, that floods
        // the JOURNAL and not the log file. The backlog stays visible because `silent()` is also false on the
        // announcer's periodic summary pass, so this line rides that ONE clock and keeps no rate limiter of its own
        // (`vike_execution::recon::ReconcileHeldTransitions::silent`).
        //
        // ⚠ The verdict is over the held-set IDENTITIES, not over `n_alerts`: two alerts sharing one identity are one
        // divergence (that is what bounds the store), so a pass whose COUNT moved while its identity set did not is a
        // repetition and stays quiet. A venue with nothing held at all is silent: a heartbeat there is noise, and
        // `CoreSnapshot.recon.last_pass_timestamp` (set above, published every pass) is the liveness signal.
        if n_events > 0 || !transitions.silent() {
            // One line a pass, never one an event: the cold path's logging budget.
            tracing::info!(
                target: "vike_core::reconcile",
                venue = %venue,
                // ⚠ WHICH pass. At fifty accounts of one exchange this line fires up to fifty
                // times an interval, and `venue=binance events=0 alerts=1` fifty times over is
                // not a report. Equal to `venue` on a venue with one account.
                account = %account_key,
                events = n_events,
                alerts = n_alerts,
                "reconcile pass folded"
            );
        }
    }

    /// The closed `&self` region of [`Self::reconcile_reports`]: this engine's local view, the pure diff, the balance
    /// verdict, the persistence filter, the adopt context, the instance-origin stamp and `resolve`. `local`,
    /// `local_view` and `adopt` all borrow inside it and die at `resolve`, so nothing borrowed leaves it: the caller
    /// gets the owned `ReconcilePassOutcome`, the balance verdict as a Copy `BalancePlan`, the account's streak for
    /// `open_reconcile_pass` and whether the policy folds a missed fill this pass (`drop_what_the_booking_explains`
    /// then judges the folded book). It reads this engine, the account's last `ReconcilePassMark`,
    /// `config.journal_view_provider`, `order_client_id_gen.origin()` and `engine.now_ms`, and writes nothing.
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    #[expect(clippy::too_many_arguments)]
    fn reconcile_compute(
        &self,
        index: usize,
        venue: &str,
        quote_asset: vike_model::Asset,
        orders: &[vike_model::OrderStatusReport],
        fills: &[vike_model::FillReport],
        positions: &[vike_model::PositionStatusReport],
        policy: vike_execution::recon::ReconcilePolicy,
        balance: Option<f64>,
        reconcile_balance: bool,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance,
        generate_missing_orders: bool,
        unread: &[String],
        unread_symbols: &[vike_marketdata::Symbol],
        account_key: AccountRef,
        cover: &reconcile_pass::ReconcilePassCover,
        filled_while_down: &[OrderIdKey],
        read_ms: i64,
    ) -> (
        vike_execution::recon::ReconcilePassOutcome,
        BalancePlan,
        vike_execution::recon::ReconcileStreak,
        bool,
    ) {
        let local = self.engine(index).local_view();
        // The journal cross-check: the root-supplied provider builds the venue's `ReconcileJournalView` from the
        // materialized exec log, and `Some(&journal)` turns on the three-way check. `None` (no provider) is the two-way
        // local-vs-venue comparison, and it is every live mount today: no production root supplies a provider
        // (`ReconcileJournalViewHook`'s doc). A bounded lookback query, once a pass.
        let sessions = self.hot.engine.registry.sessions().as_face();
        // the view reads the exec log's texts (a real edge): the host's hook opens the core's render face to read them
        let journal = self.hot.config.journal_view_provider.as_ref().map(|p| {
            let face: Arc<dyn OrderSessionsRender> = self.hot.engine.registry.sessions().clone();
            p(venue, &face)
        });
        let local_view = local.as_view();
        // A spot row's local dust under the symbol's OWN lot is flat, like the wallet's (decision 0276);
        // an unadmitted symbol has none and is compared unrounded, never on the mount's lot.
        let engine = self.engine(index);
        let mut divergences = vike_execution::recon::diff_scoped(
            orders,
            fills,
            positions,
            &local_view,
            journal.as_ref(),
            unread,
            &|symbol| engine.gate.limits.own_lot_size(symbol.into(), engine.symbol.as_str().into()),
        );
        // The TERMS of each matched order (`vike_execution::recon::diff_order_terms`), when the pass's
        // policy compares them (`ReconcilePolicy::order_terms`: every named preset; a pass journaled
        // before the key compares none, so a replay folds what it folded). On the engine's grid for
        // the symbol (a price on its tick, a size on its lot, the size only where the venue's row
        // states the TOTAL: `vike_venues::venue_modify::report_quantity_is_total`); a modify sent or
        // answered within the last pass, or a cancel-then-new modify in flight, races the venue's row
        // and is left alone.
        if policy.order_terms.is_some() {
            let engine = self.engine(index);
            let now = self.hot.engine.now_ms;
            divergences.extend(vike_execution::recon::diff_order_terms(
                orders,
                &local_view,
                &|symbol| engine.gate.limits.grid_for(symbol.into()),
                vike_venues::venue_modify::report_quantity_is_total(engine.venue),
                &|key| {
                    engine.modify_settling(key, now)
                        || (!self.cold.modifies.is_empty() && self.modify_in_flight(*key))
                },
            ));
        }
        // Feature 2 (`flags.reconcile_balance` on): the balance is a first-class DIFFED dimension. Off (the default),
        // the silent seed runs after `resolve` (`apply_reconcile_balance`) and `diff_balance` is not reached.
        //
        // ⚠ **The three verdicts are THREE DIFFERENT WRITES** (`vike_execution::recon::ReconcileBalanceCheck`'s doc
        // carries the algebra):
        //
        //   - `Adopt`: FIRST SYNC only (`BalanceMode::Delta`, or no `realized_at_sync`). Take the venue's figure whole
        //     and anchor the realized-PnL baseline beside it. This is what keeps a COLD START usable: without it a
        //     fresh live mount stays in `Delta` and judges every order against the arbitrary `seed_cash`.
        //   - `Anchored { expected, .. }`: ROLL THE LOCAL FIGURE FORWARD, on every diffed pass and whether or not a
        //     drift was raised. It adopts NOTHING: `expected` is `balance + (realized_pnl − baseline)`, the local
        //     number with this daemon's OWN realized PnL folded in, and writing it back (with the baseline moved to
        //     `realized_pnl`) leaves the next pass's `expected` bit-unchanged, and equity with it:
        //     `Account::realized_since_balance_sync` reads the same PnL from this same anchor. What it BUYS is that the
        //     `balance` an operator reads and a `Snapshot` holds stays current.
        //   - `Anchored { drift: Some(d), .. }`: the venue's figure is beyond tolerance. `d` flows through the SAME
        //     `resolve`/policy machinery as every other kind.
        //
        // ⚠ THIS PASS's anchor never moves onto the venue's number. Re-anchored on every pass, the tolerance is
        // unbounded IN AGGREGATE: the next pass measures drift from the venue's own number, so a sub-threshold move
        // absorbed this pass is absorbed again the next one, forever, with nothing ever raised. With the default
        // `ReconcileBalanceTolerance` on a 250k account that is 25 a pass at the 60 s interval default, about 36k a
        // day, silently, on an account a third party can fund or drain.
        //
        // What that buys a deployment is NOT claimed here: `reconcile_reports`'s doc says why.
        let mut balance_seed: Option<f64> = None;
        let mut balance_roll: Option<f64> = None;
        // Captured for the crossing line (`apply_reconcile_balance`, through `BalancePlan::crossed`).
        let mut balance_crossed: Option<(f64, f64)> = None;
        if reconcile_balance {
            // The `BalanceDrift` frame is stamped by the read, not by this fold: a fill after the read is not in its figure.
            let read_at = if read_ms == 0 { self.hot.engine.now_ms } else { read_ms };
            match vike_execution::recon::diff_balance(
                &local_view,
                balance,
                quote_asset.word(),
                balance_tol,
                read_at,
            ) {
                vike_execution::recon::ReconcileBalanceCheck::NotReported => {}
                vike_execution::recon::ReconcileBalanceCheck::Adopt(b) => balance_seed = Some(b),
                vike_execution::recon::ReconcileBalanceCheck::Anchored { expected, drift } => {
                    balance_roll = Some(expected);
                    if let Some(d) = drift {
                        if let vike_execution::recon::ReconcileDivergence::BalanceDrift {
                            venue_balance,
                            ..
                        } = &d
                        {
                            balance_crossed = Some((expected, *venue_balance));
                        }
                        divergences.push(d);
                    }
                }
            }
        }
        // TWO PASSES IN A ROW (decision 0043 as amended 2026-11-21, `vike_execution::recon::persist`): only what the
        // account's previous pass raised too reaches `resolve`, so a read-then-fold race that heals by the next pass
        // is never held, alerted or applied, under any policy. Proven at once: a fill of our order the restore hook
        // found FILLED WHILE DOWN this pass (`book_own_fills_filled_while_down` books it now), and a balance move a
        // fill or a liquidation this book refused explains (`adopt_cash_the_book_left_out` takes it on one sighting).
        // A sighting the pass's own fold of a missed fill explains is forgotten once it folded (`reconcile_reports`).
        let empty = vike_execution::recon::ReconcileStreak::default();
        let previous = self.cold.reconcile_pass.get(&account_key).map_or(&empty, |m| &m.streak);
        let unfolded_cash = self.engine(index).account.has_unfolded_cash();
        let raised_fills: Vec<vike_execution::recon::ReconcileDivergence> = divergences
            .iter()
            .filter(|d| matches!(d, vike_execution::recon::ReconcileDivergence::MissingFill(_)))
            .cloned()
            .collect();
        let (divergences, streak) = vike_execution::recon::persist(
            previous,
            divergences,
            sessions,
            // By the law a held row is judged by, so a sighting on a symbol this pass did not read stays pending.
            |kind, symbol| reconcile_pass::judges(cover, unread_symbols, kind, symbol),
            |d| match d {
                vike_execution::recon::ReconcileDivergence::MissingFill(f) => {
                    f.order_client_id.is_some_and(|key| filled_while_down.contains(&key))
                }
                vike_execution::recon::ReconcileDivergence::BalanceDrift { .. } => unfolded_cash,
                _ => false,
            },
        );
        // The crossing line and the deposit step speak of a drift this pass holds or folds, not of a pending one.
        if !divergences
            .iter()
            .any(|d| matches!(d, vike_execution::recon::ReconcileDivergence::BalanceDrift { .. }))
        {
            balance_crossed = None;
        }
        // `generate_missing_orders` rode in on THIS pass's `ReconcileReports`: the fold thread has no other view of
        // `vike_tradehub_core::ReconcileConfig` (that struct's doc). It becomes `resolve`'s `ReconcileAdoptContext`,
        // built from the same pass's fill reports and the engine's seen trade ids (as in
        // `vike_execution::recon::run_pass`, the offline twin of this composition).
        let fill_order_ids: std::collections::HashSet<_> =
            fills.iter().map(|f| &f.venue_order_id).collect();
        let adopt =
            generate_missing_orders.then_some(vike_execution::recon::ReconcileAdoptContext {
                pass_fill_order_ids: &fill_order_ids,
                seen_trade_ids: local_view.seen_trade_ids,
            });
        // Stamp THIS core's own instance origin onto the pass's policy, so a divergence naming another deployment's
        // order is recognised and not folded blind (`vike_execution::recon::mode_applies_divergence`). The tag comes
        // off the order client id GENERATOR, not off configuration: it is the identity on the wire, and it is restored
        // from the journal's `order_client_id_session`, so a replay reaches the same fold decision on any box
        // (`ReconcilePolicy::local_instance_origin` argues both halves). An explicitly supplied identity wins, and a
        // core minting untagged ids stamps nothing.
        let mut policy = policy;
        if policy.local_instance_origin.is_none()
            && let Some(tag) = self.hot.order_client_id_gen.origin()
            // An unparseable tag cannot happen while `with_origin` is the only stamper (it starts from a validated
            // `OrderClientIdOrigin`), so the `Err` fall-through is a fail-SAFE, not a real branch: no identity is
            // stamped.
            && let Ok(origin) = vike_model::OrderClientIdOrigin::parse(tag)
        {
            policy.local_instance_origin = Some(origin);
        }
        // A missed fill raised once and not confirmed yet still nets a drift confirmed beside it (the venue's position
        // row already holds it, so `hybrid` would correct it and then fold the fill as well), and a position leg under the
        // symbol's own lot is float residue of that netting (`resolve_scoped`'s doc; decision 0043 as amended 2026-11-22).
        let pending: Vec<_> =
            raised_fills.into_iter().filter(|d| !divergences.contains(d)).collect();
        // A missed fill the POLICY folds (`external-quarantine`, `hybrid`, `synthesize`) moves the book this pass judged,
        // as the booking does (decision 0043 as amended 2026-12-18).
        let policy_folds_fill = divergences.iter().any(|d| {
            matches!(d, vike_execution::recon::ReconcileDivergence::MissingFill(_))
                && vike_execution::recon::mode_applies_divergence(&policy, d, sessions)
        });
        let recon = vike_execution::recon::resolve_scoped(
            divergences,
            &pending,
            sessions,
            &policy,
            None,
            adopt,
            &|symbol| engine.gate.limits.own_lot_size(symbol.into(), engine.symbol.as_str().into()),
        );
        (
            recon,
            BalancePlan {
                seed: balance_seed,
                roll: balance_roll,
                crossed: balance_crossed,
                adopted: None,
            },
            streak,
            policy_folds_fill,
        )
    }

    /// **Our OWN order's fill that landed while the node was down is booked by the pass, under every policy**
    /// (owner ruling 2026-11-20, amending decisions 0043 and 0120, which hold the case: a restart cancels no order, so
    /// a deploy can land in a resting order's fill). `own` is what the restore hook spent as FILLED WHILE DOWN this
    /// pass (`restore.rs`'s `restore_filled`: an order of a mounted slot the ownership file proves ours, so its mount
    /// hears the fill). A `MissingFill` alert whose fill names one of them by order client id AND is stamped WHILE THE
    /// ACCOUNT WAS DOWN moves into `recon.events`, oldest first: the events an operator's confirm would fold. That is
    /// strictly after the restored journal's last record (`CoreConfig::restored_downtime_ms`'s first half) and
    /// strictly before this process FIRST started a link that reaches the account's book: the earliest
    /// `Engine::venue_link_started_ms` of the engines carrying the account's route key (a stopped one's too, so a
    /// later start of the account never moves it, and a link flap or a gatewayhub restart starts no engine) and of
    /// every engine of the same venue and tier whose `Engine::venue_book` is the account's or that either side cannot
    /// tell (a SHARED BOOK: another label's engine receives and folds the account's fills from its own link, so an
    /// order of a label that started hours later must not be booked twice); a start nobody stated counts as the boot.
    /// Each is taken right before the adapter start was asked, so at or before the link came up (owner ruling
    /// 2026-11-20, the second that day: a fill stamped after the boot and before the account's adapter was up is in
    /// the down window). An account with no such instant (no venue link was started for it, a test's engine) ends at
    /// the boot, the downtime's second half, never later. The trade id then enters the ledger, so a later pass raises
    /// nothing for it and a live delivery of the same fill is a duplicate the ledger refuses. The pass folds them
    /// before a write of the venue's whole cash figure (`reconcile_reports`), which already holds their commission
    /// and PnL.
    ///
    /// ⚠ **No downtime, no booking.** A start with no journal, a fresh or moved-aside one (a deploy's journal move) or
    /// a snap-only restore states none: its ledger lacks the fills the previous process folded, so every older fill
    /// reads as missing (132 such rows after the 2026-11-19 23:07 move). A fill stamped at or before the journal's
    /// end may have been folded by, or missed while, the previous process: held. One stamped at or after the account's
    /// link start may have come over that link and been missed while it ran: held. A stamp a client took when it READ
    /// the row (IBKR's socket client stamps `vike_model::now_ms()` at the fetch) is after that start ON ONE CLOCK,
    /// since a pass reads only once the account's engine exists: held, and an operator's confirm books it as it always
    /// did. So are a foreign order's fill, a fill row that names our order only by its venue order id, a pending
    /// mount's order (booked by the pass after its mount binds) and every other kind. A row an earlier pass held for a
    /// fill booked here goes.
    ///
    /// ⚠ **Declared residual: two clocks.** The read is stamped on the gatewayhub's clock and the start on this
    /// process's, so a gatewayhub on another host whose clock runs behind by more than the start-to-first-read span (or
    /// a backward wall-clock step) can stamp a read inside the window, and that IBKR fill would be booked. No signal
    /// tells such a client's rows apart today (decision 0043's second amendment of 2026-11-20).
    ///
    /// **The UP window: our own fill missed while the node ran is booked too, under every policy** (owner, 2026-11-21,
    /// amending decisions 0043 and 0120 again: a private stream reset right after a fill and the reconnect's history
    /// read had not indexed it yet). A `MissingFill` alert is booked, oldest first with the down window's, when its
    /// fill is stamped at or after that same link start (so after the down window, never inside it), names an order of
    /// THIS engine's registry that a mount minted (`mount_of_key_on`: an order this process placed, or one the restore
    /// adopted), and its venue names one fill by one trade id on its stream and in its history
    /// (`vike_venues::venue_fill_identity::stream_and_history_share_the_trade_id`, a NAMED row per venue). Every alert
    /// that reaches here was raised by two passes in a row (`vike_execution::recon::persist`), which is the one
    /// counter; a later stream or replay delivery of the booked trade id is a duplicate the ledger refuses. Held as
    /// before: a foreign order's fill, a row naming our order only by its venue order id, an operator's order (no
    /// mount), an order the restore found filled while down outside the down window (it is in no registry) on the pass
    /// that found it (the seam below books it on the next), a venue whose row is not `Same` (IBKR's rows carry the READ
    /// time), and an account whose link start this process cannot tell on a boot that states no clock.
    ///
    /// **The shutdown seam: a restored resting order's fill the restored ledger lacks is booked WHATEVER ITS STAMP**
    /// (the owner's "yes" of 2026-11-22, amending decisions 0043 and 0120 again: a buy filled just BEFORE the restored
    /// journal's last record, the shutdown `Snapshot` still listed the order resting and the ledger lacked the trade,
    /// so it fell between the two windows and was held). A `MissingFill` (so its trade id is in no ledger this pass
    /// reads) is booked when ALL hold: its order is one the restore hook spent as FILLED WHILE DOWN on an earlier pass
    /// of this process (`spent_filled_of_key`: a mounted slot's order the restored state held resting) and a mount
    /// still owns it; the boot folded a journal (`CoreConfig::restored_downtime_ms` is stated: with none, or a moved
    /// one, the ledger is not the restored one); no engine on the account's book (the same set that bounds the window)
    /// has folded that trade id; and its venue's row is `Same`. Not the restore's proof of THIS pass, so `persist`
    /// confirmed it from the previous pass's streak: two passes in a row saw it. Held as before: a fill stamped before
    /// the window of an order the restore did not spend so (a foreign one, an operator's, one this process placed),
    /// and any such row on a venue not `Same`.
    ///
    /// An order is named by KEY here (`own` is the restore's keys, the registry is asked by key, a held row's fill is
    /// matched by its trade and key); the note's names are rendered through the table. An alert's fill event carries
    /// its order's key, read as it is: nothing is parsed here.
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`; it books only on a pass whose
    /// restore hook spent a fill as FILLED WHILE DOWN.
    fn book_own_fills_filled_while_down(
        &mut self,
        index: usize,
        account_key: AccountRef,
        own: &[OrderIdKey],
        recon: &mut vike_execution::recon::ReconcilePassOutcome,
    ) -> bool {
        let me = self.engine(index);
        let up = vike_venues::venue_fill_identity::stream_and_history_share_the_trade_id(me.venue);
        if own.is_empty() && !up {
            return false;
        }
        let downtime = self.hot.config.restored_downtime_ms;
        let boot = downtime.map(|(_, boot)| boot);
        // Another engine on the account's book folds the account's fills from its own link: the same account, or the
        // same venue and tier on the same book or on one either side cannot tell. A start nobody stated is the boot.
        let may_share_the_book = |e: &Engine<C>| {
            e.route_key == me.route_key
                || (e.venue == me.venue
                    && e.tier == me.tier
                    && (e.venue_book.is_none()
                        || me.venue_book.is_none()
                        || e.venue_book == me.venue_book))
        };
        let book: Vec<&Engine<C>> = std::iter::once(&self.hot.engine)
            .chain(self.hot.extra_engines.iter().map(|(_, e)| e))
            .filter(|e| may_share_the_book(e))
            .collect();
        // `None` sorts first: a start nobody stated, on a boot that states no clock, leaves the bound unknown.
        let Some(until) = book.iter().map(|e| e.venue_link_started_ms.or(boot)).min().flatten()
        else {
            return false;
        };
        // engine `index`'s order keyed so, minted by a mount: asked by the key, nothing rendered
        let mounts_own = |key: OrderIdKey| self.mount_of_key_on(Some(index), key).is_some();
        // The shutdown seam (the doc's last paragraph): not this pass's restore proof, so a second sighting.
        let at_the_seam = |f: &vike_model::events::FillEvent, key: OrderIdKey| {
            up && downtime.is_some()
                && !own.contains(&key)
                && self.spent_filled_of_key(key)
                && mounts_own(key)
                && !book.iter().any(|e| e.account.has_folded_fill(&f.trade_id))
        };
        let is_ours = |e: &vike_model::events::Event| {
            let vike_model::events::Event::Fill(f) = e else { return false };
            let key = f.order_client_id;
            if at_the_seam(f, key) {
                true
            } else if f.timestamp < until {
                downtime.is_some_and(|(end, _)| f.timestamp > end) && own.contains(&key)
            } else {
                up && mounts_own(key) && me.registry.contains_key(&key)
            }
        };
        let (mut booked, held): (Vec<_>, Vec<_>) =
            std::mem::take(&mut recon.alerts).into_iter().partition(|a| {
                a.kind == vike_model::ReconcileDivergenceKind::MissingFill
                    && a.proposed_events.iter().any(is_ours)
            });
        recon.alerts = held;
        // Oldest first, as the stream would have folded them: a venue's history lists newest first (bybit's
        // `execution/list`), and the order decides the average price, the realized PnL and what the mount hears.
        booked.sort_by_key(|a| {
            a.proposed_events.iter().find_map(|e| match e {
                vike_model::events::Event::Fill(f) => Some(f.timestamp),
                _ => None,
            })
        });
        let fills: Vec<(&vike_model::events::FillEvent, OrderIdKey)> = booked
            .iter()
            .flat_map(|a| &a.proposed_events)
            .filter_map(|e| match e {
                vike_model::events::Event::Fill(f) => Some((f, f.order_client_id)),
                _ => None,
            })
            .collect();
        if fills.is_empty() {
            return false;
        }
        let seam = fills.iter().filter(|&&(f, key)| at_the_seam(f, key)).count();
        let missed_while_up =
            fills.iter().filter(|&&(f, key)| !at_the_seam(f, key) && f.timestamp >= until).count();
        self.cold.reconcile_alerts.retain(|_, h| {
            !(h.route_key == account_key
                && h.kind == vike_model::ReconcileDivergenceKind::MissingFill
                && h.proposed_events.iter().any(|e| {
                    matches!(e, vike_model::events::Event::Fill(f) if fills.iter().any(|&(b, key)|
                        b.trade_id == f.trade_id && key == f.order_client_id))
                }))
        });
        // rendered for the note's words only
        let names: Vec<OrderClientId> =
            fills.iter().map(|&(_, key)| self.name_of_key(key)).collect();
        let count = names.len();
        let (while_down, while_up) = (count - missed_while_up - seam, missed_while_up);
        let orders = vike_errors::List::texts(names.iter().take(super::boot_restore::NOTE_SAMPLE));
        let note = match count.saturating_sub(super::boot_restore::NOTE_SAMPLE) {
            0 => NoteCoreRecon::BookedOwnFills {
                fills: count,
                while_down,
                while_up,
                seam,
                account: account_key,
                orders,
            },
            more => NoteCoreRecon::BookedOwnFillsMore {
                fills: count,
                while_down,
                while_up,
                seam,
                account: account_key,
                orders,
                more,
            },
        };
        tracing::warn!(target: "vike_core::reconcile", "{note}");
        self.say_recon(&note);
        // Ahead of an `AccountState` the pass folds (a policy that folds `BalanceDrift`): that figure is the venue's
        // cash whole, which already holds these fills' commission and PnL.
        let at = recon
            .events
            .iter()
            .position(|e| matches!(e, vike_model::events::Event::AccountState(_)))
            .unwrap_or(recon.events.len());
        let after = recon.events.split_off(at);
        recon.events.extend(booked.into_iter().flat_map(|a| a.proposed_events));
        recon.events.extend(after);
        true
    }

    /// **A pass that booked our own fills judges the book on what those bookings left** (decision 0043 as amended
    /// 2026-11-22). `reconcile_compute` diffs the book BEFORE [`Self::book_own_fills_filled_while_down`] books, so
    /// without this step a position or cash gap of exactly the booked fills reaches the held store beside the booking
    /// that closed it. Called once those fills have folded: the pass's own position rows and cash figure are diffed
    /// again against the book (the same `diff_scoped` and `diff_balance`, with the same tolerances), and an alert of
    /// this pass that a booked fill can explain (a position kind, `BalanceDrift`) and the folded book no longer raises
    /// is dropped. One the folded book still raises (a real gap beside the booking) is held as before; its legs resize
    /// the book from before the booking, so its confirm refuses (the book moved) and the next pass raises it again
    /// against the folded book. Returns what the folded book still raises, from which the caller's streak forgets the
    /// rest (`vike_execution::recon::ReconcileStreak::forget_explained`, decision 0043 as amended 2026-12-18): a
    /// sighting the booking explained is no sighting, so a race of the same gap on the next pass is its first. A
    /// missed fill the POLICY folds (`external-quarantine`, `hybrid`, `synthesize`) is judged the same way, so
    /// `external-quarantine` holds no drift of exactly the fill it folded.
    ///
    /// How often: once per delivered reconcile pass that booked our own fills or folded a missed fill under its
    /// policy; never on another pass.
    fn drop_what_the_booking_explains(
        &self,
        index: usize,
        positions: &[vike_model::PositionStatusReport],
        unread: &[String],
        quote_asset: vike_model::Asset,
        (balance, read_ms): (Option<f64>, i64),
        reconcile_balance: bool,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance,
        recon: &mut vike_execution::recon::ReconcilePassOutcome,
    ) -> Vec<vike_execution::recon::ReconcileDivergence> {
        let engine = self.engine(index);
        let local = engine.local_view();
        let view = local.as_view();
        // No order or fill rows: a booked fill moves only the book's positions and cash.
        let mut still = vike_execution::recon::diff_scoped(
            &[],
            &[],
            positions,
            &view,
            None,
            unread,
            &|symbol| engine.gate.limits.own_lot_size(symbol.into(), engine.symbol.as_str().into()),
        );
        if reconcile_balance
            && let vike_execution::recon::ReconcileBalanceCheck::Anchored { drift: Some(d), .. } =
                vike_execution::recon::diff_balance(
                    &view,
                    balance,
                    quote_asset.word(),
                    balance_tol,
                    if read_ms == 0 { self.hot.engine.now_ms } else { read_ms },
                )
        {
            still.push(d);
        }
        recon.alerts.retain(|a| {
            !vike_execution::recon::a_fill_can_explain(a.kind)
                || still.iter().any(|d| raises_the_row_of(d, a, engine.registry.sessions()))
        });
        still
    }

    /// Fold one event of a pass ([`Self::publish_reconciled`]). A fill whose cash the venue figure adopted at the
    /// account's first sync already holds (`cash_holds`, `ReconcilePassMark::cash_holds`; spent here once it folds)
    /// moves the position and the realized PnL but not the cash (decision 0043 as amended 2026-11-22): `balance` goes
    /// back to what it was and the realized-PnL anchor moves with the PnL, so the cash reconcile's `expected` counts
    /// neither its commission nor its PnL a second time, and what the figure paid for (`Account::paid_at_balance_sync`) moves
    /// by what the fill moved it, so equity counts its cost once. Returns the engine's verdict on the event, which the pass counts to
    /// decide its `Snapshot`.
    ///
    /// How often: once per event a reconcile pass folds.
    fn fold_reconciled(
        &mut self,
        index: usize,
        event: vike_model::events::Event,
        cash_holds: &mut Vec<(vike_marketdata::Symbol, vike_model::events::TradeId)>,
    ) -> vike_execution::EventBusFold {
        let held = match &event {
            vike_model::events::Event::Fill(f) => cash_holds
                .iter()
                .position(|(symbol, trade)| *trade == f.trade_id && *symbol == f.symbol),
            _ => None,
        };
        let Some(at) = held else {
            return self.publish_reconciled(index, event);
        };
        let mark = self.engine(index).account.figure_mark();
        let fold = self.publish_reconciled(index, event);
        if fold == vike_execution::EventBusFold::Dropped {
            return fold;
        }
        cash_holds.swap_remove(at);
        // The figure holds its commission and PnL, and paid for what it bought (`Account::keep_in_figure`).
        self.engine_mut(index).account.keep_in_figure(mark);
        fold
    }

    /// The share of a confirmed position leg on `symbol` of `account`, which grew the book's holding by `grew`, that the
    /// account's first sync already paid for (`ReconcilePassMark::position_holds`): up to the quantity that sync found
    /// off the book, which it spends, so no more than the sync paid for is counted paid. `0.0` for a leg that grew
    /// nothing or a symbol it holds none of.
    ///
    /// How often: once per position leg an operator's confirm folds.
    fn spend_position_hold(
        &mut self,
        account: AccountRef,
        symbol: vike_marketdata::Symbol,
        grew: f64,
    ) -> f64 {
        let Some(mark) = self.cold.reconcile_pass.get_mut(&account) else { return 0.0 };
        let Some(at) = mark.position_holds.iter().position(|(s, _)| *s == symbol) else {
            return 0.0;
        };
        if grew <= 0.0 {
            return 0.0;
        }
        let used = mark.position_holds[at].1.min(grew);
        mark.position_holds[at].1 -= used;
        if mark.position_holds[at].1
            <= vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE
        {
            mark.position_holds.swap_remove(at);
        }
        used / grew
    }

    /// **A deposit needs no human: under the policy that opts in (`quarantine`, the default) the
    /// pass ITSELF adopts a held `BalanceDrift` whose venue cash is ABOVE the expected local figure
    /// by more than the tolerance** (the tolerance is `diff_balance`'s and is not widened here: a
    /// move inside it raises no drift at all). Option B of the decision record
    /// `docs/decisions/0179-a-pure-increase-of-free-balance-is-adopted-by-reconcile-under-quarantine.md`.
    ///
    /// It moves the alert `resolve` raised into `recon.events`: the SAME `Event::AccountState` an
    /// operator `confirm_reconcile` would fold, through the same `publish_to`. `apply_reconcile_balance`
    /// then writes the ABSORBED line and ring note (the wording a folding policy already writes)
    /// because no `BalanceDrift` alert is left; the fold re-anchors the cash baseline on the venue's
    /// figure, so the next pass agrees and the announcement is one-shot.
    ///
    /// ⚠ **Adopted only when NOTHING ELSE is held or moved for this account**
    /// ([`Self::balance_adoption_is_blocked`] has the law): an unexplained increase includes the realized
    /// profit of a position closed EXTERNALLY, and adopting the cash while the book still holds the
    /// phantom (or still owes the unbooked fill) counts that profit twice once the row is confirmed. It
    /// is adopted on the first pass where nothing blocks.
    ///
    /// ⚠ **And only while the BOOK IS FLAT, on the SAME figure twice** (decision 0179's amendment of
    /// 2026-10-31):
    ///
    /// * **Flat book** ([`Self::book_is_flat`]): the account holds no open position and no live order.
    ///   Cash that a POSITION causes (an IBKR short's proceeds, a perp wallet figure that includes
    ///   unrealized PnL) cannot be told from a deposit without a per-venue statement of what the
    ///   venue's balance figure means, and a live order may have filled at the venue before its fill
    ///   reached this book. Otherwise the increase stays HELD until the first pass that finds the
    ///   book flat.
    /// * **Seen twice** ([`Self::previous_pass_saw_this_balance`]): the account's PREVIOUS pass held a
    ///   `BalanceDrift` carrying exactly this venue figure. A funding payment or a closing fill that
    ///   the venue has credited but this book folds a moment later (bybit, okx and hyperliquid fold
    ///   funding from a 60 s poller) would otherwise be adopted from the venue AND booked again by its
    ///   own event. A real deposit lands one pass later; a figure that moves between two passes is
    ///   never adopted. The standing row IS the memory: no new state, no journal frame. The row stands from
    ///   the drift's SECOND pass in a row (`vike_execution::recon::persist` keeps the first pending), so a
    ///   deposit is adopted on its third pass.
    ///
    /// ⚠ A DECREASE is never adopted here: a withdrawal or a liquidation is exactly the surprise
    /// decision 0043 holds, and `hybrid`, `synthesize` and `external-quarantine` behave as they did.
    ///
    /// It depends on the account's held store, as `confirm_reconcile` does; `replay_offline` re-derives it
    /// from the replayed tail (the module doc of `reconcile_adopts_deposit_replay.rs` has the argument and
    /// the pins).
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    fn adopt_a_pure_balance_increase(
        &self,
        index: usize,
        account_key: AccountRef,
        cover: &reconcile_pass::ReconcilePassCover,
        unread: &[vike_marketdata::Symbol],
        streak: &vike_execution::recon::ReconcileStreak,
        adopts: bool,
        plan: &mut BalancePlan,
        recon: &mut vike_execution::recon::ReconcilePassOutcome,
    ) {
        let Some((expected, venue_balance)) = plan.crossed else { return };
        if !adopts || venue_balance <= expected {
            return;
        }
        let Some(at) = recon
            .alerts
            .iter()
            .position(|a| a.kind == vike_model::ReconcileDivergenceKind::BalanceDrift)
        else {
            return;
        };
        if self.balance_adoption_is_blocked(account_key, cover, unread, streak, recon)
            || !self.book_is_flat(index)
            || !self.previous_pass_saw_this_balance(index, account_key, venue_balance)
        {
            return;
        }
        recon.events.extend(recon.alerts.remove(at).proposed_events);
        plan.adopted = Some(BalanceAdoption::Deposit);
    }

    /// **A fill or a liquidation this book did not fold still reaches the balance, with no operator:**
    /// the pass takes the venue's figure, up or down, for the two passes after one
    /// (`Account::note_unfolded_cash`: a hand trade on a symbol the engine does not accept, a liquidation
    /// of a position the book does not hold). Nothing else carries that money here: a perpetual's
    /// wallet frame of a fill is not folded, and on bybit and okx nothing ever carried it, so without
    /// this adoption its `BalanceDrift` freezes the balance until a confirm.
    ///
    /// The same event a confirm folds, under the same guards against money owed elsewhere as a deposit
    /// ([`Self::balance_adoption_is_blocked`]) and under the same policy word. What differs from
    /// [`Self::adopt_a_pure_balance_increase`] is that a decrease is taken too, because the refusal
    /// EXPLAINS the move, and that one sighting is enough, for the same reason.
    ///
    /// ⚠ **Beside an open position only on a venue whose figure is wallet cash**
    /// (`vike_venues::balance_is_wallet_cash`, and no `Cash` position, which moves any wallet by its
    /// notional): the statement decision 0179 waits for. Elsewhere it waits for a flat book, inside the
    /// leave. ⚠ A third party's withdrawal in the same two passes is taken with it, and the ABSORBED line
    /// names the amount.
    ///
    /// A replay re-derives it: the refusal and the pass are journaled, and the first pass after a base
    /// `Snapshot` adopts the venue's figure anyway (`Account::restore` keeps no anchor).
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    fn adopt_cash_the_book_left_out(
        &self,
        index: usize,
        account_key: AccountRef,
        cover: &reconcile_pass::ReconcilePassCover,
        unread: &[vike_marketdata::Symbol],
        streak: &vike_execution::recon::ReconcileStreak,
        adopts: bool,
        plan: &mut BalancePlan,
        recon: &mut vike_execution::recon::ReconcilePassOutcome,
    ) {
        let engine = self.engine(index);
        if !adopts || plan.adopted.is_some() || !engine.account.has_unfolded_cash() {
            return;
        }
        let Some(at) = recon
            .alerts
            .iter()
            .position(|a| a.kind == vike_model::ReconcileDivergenceKind::BalanceDrift)
        else {
            return;
        };
        let cash_is_wallet = vike_venues::balance_is_wallet_cash(engine.venue, &engine.symbol)
            && !engine
                .account
                .positions
                .values()
                .any(|p| p.size != 0.0 && p.margin_mode == vike_model::MarginMode::Cash);
        if self.balance_adoption_is_blocked(account_key, cover, unread, streak, recon)
            || !(cash_is_wallet || self.book_is_flat(index))
        {
            return;
        }
        recon.events.extend(recon.alerts.remove(at).proposed_events);
        plan.adopted = Some(BalanceAdoption::LeftOut);
    }

    /// The guard both adoptions share: the pass folded something else, or this account holds (or this
    /// pass raised) a row that owes money the venue's figure may already hold, so taking the figure now
    /// would count it twice once the row is confirmed (`ReconcileDivergenceKind::blocks_balance_adoption`:
    /// position rows, a `MissingFill`, `MissingTerminal`, `UnknownOrder`, `JournalDivergence`). A row
    /// of another account never blocks (the store is read by `route_key`); a standing row this pass judges
    /// and no longer raises is about to be pruned, so it does not block either, by the prune's own law
    /// (`reconcile_pass::pass_judges`): a row on a symbol this pass did not read (`unread`) stands, and blocks,
    /// and a held `MissingFill` is judged by no pass, so it blocks until an operator confirms it, the book
    /// folds that very fill, or a confirm of the position row beside it supersedes it. A row the gone-figure
    /// prune drops after this (`prune_gone_position_rows`) still blocks on that one pass. A blocking
    /// divergence this pass raised and the persistence filter keeps PENDING (`streak`) blocks as a raised
    /// one did: the figure may hold its money all the same. The streak keeps a sighting by the same law
    /// (`reconcile_pass::judges`), so one on a symbol this pass did not read is still pending here.
    ///
    /// How often: at most twice per delivered reconcile pass, once from each balance adoption.
    fn balance_adoption_is_blocked(
        &self,
        account_key: AccountRef,
        cover: &reconcile_pass::ReconcilePassCover,
        unread: &[vike_marketdata::Symbol],
        streak: &vike_execution::recon::ReconcileStreak,
        recon: &vike_execution::recon::ReconcilePassOutcome,
    ) -> bool {
        !recon.events.is_empty()
            || recon.alerts.iter().any(|a| a.kind.blocks_balance_adoption())
            || streak.pending(vike_model::ReconcileDivergenceKind::blocks_balance_adoption)
            || self.cold.reconcile_alerts.values().any(|h| {
                h.route_key == account_key
                    && h.kind.blocks_balance_adoption()
                    && !reconcile_pass::pass_judges(cover, unread, h)
            })
    }

    /// The flat-book half of [`Self::adopt_a_pure_balance_increase`]: `true` when engine `index` holds
    /// no open position (any non-zero `size`, the engine's own test: a closed position leaves a
    /// zero-size entry behind) and no LIVE order (`OrderStatus::is_live`: every status but the five
    /// terminal ones and `Liquidated`, so an order not yet answered, a resting one and a
    /// partially filled one all count, whatever their kind or side). A resting order is a cash
    /// source that has not landed yet: it may have filled at the venue, and the venue's balance
    /// may already carry that fill while this book has not. A core-held conditional that is only
    /// ARMED is not in the registry and does not count: it cannot have touched the venue's cash.
    ///
    /// How often: at most twice per delivered reconcile pass, once from each balance adoption.
    fn book_is_flat(&self, index: usize) -> bool {
        let engine = self.engine(index);
        !engine.account.positions.values().any(|p| p.size != 0.0)
            && !engine.registry.values().any(|o| o.status.is_live())
    }

    /// The seen-twice half of [`Self::adopt_a_pure_balance_increase`]: `true` when the account's
    /// latest DELIVERED pass (`reconcile_pass`, still the previous one: this pass opens its own mark in
    /// `hold_reconcile_alerts`, after this call) raised a `BalanceDrift` row whose correcting
    /// `AccountState` carries exactly `venue_balance` for the engine's quote asset. Exact equality on
    /// purpose: it is the same decimal read twice, and a venue figure that jitters between passes
    /// is held, never adopted. A row from an older pass (a pass since
    /// then reported no balance) is not the previous pass's sighting.
    ///
    /// How often: at most once per delivered reconcile pass, from `adopt_a_pure_balance_increase`.
    fn previous_pass_saw_this_balance(
        &self,
        index: usize,
        account_key: AccountRef,
        venue_balance: f64,
    ) -> bool {
        let Some(mark) = self.cold.reconcile_pass.get(&account_key) else { return false };
        let asset = self.engine(index).quote_asset;
        self.cold.reconcile_alerts.values().any(|h| {
            h.route_key == account_key
                && h.kind == vike_model::ReconcileDivergenceKind::BalanceDrift
                && h.raised_sequence == mark.sequence
                && h.proposed_events.iter().any(|e| {
                    matches!(e, vike_model::events::Event::AccountState(s)
                        if s.balances.iter().any(|(a, v)| *a == asset && *v == venue_balance))
                })
        })
    }

    /// The balance-application step of [`Self::reconcile_reports`], between `resolve` and the event
    /// fold (after the fold on a pass that writes the venue's cash whole, whose figure already holds
    /// the folded fills): the cash reconcile's FIRST SYNC and ROLL-FORWARD writes plus the folded-crossing line, or the
    /// legacy silent seed when `reconcile_balance` is off. It writes `recon.snapshot.balance`, the
    /// routed engine's `Account` and the ring, and folds no event. Each write is argued by the
    /// comment block below.
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    fn apply_reconcile_balance(
        &mut self,
        index: usize,
        venue: vike_model::Venue,
        account_key: AccountRef,
        quote_asset: vike_model::Asset,
        plan: &BalancePlan,
        balance: Option<f64>,
        reconcile_balance: bool,
        (read_ms, own_from): (i64, u64),
        recon: &mut vike_execution::recon::ReconcilePassOutcome,
    ) {
        let BalancePlan {
            seed: balance_seed,
            roll: balance_roll,
            crossed: balance_crossed,
            adopted,
        } = *plan;
        // Balance application. Two mutually-exclusive paths, gated by `reconcile_balance`:
        //
        // - ON: any BEYOND-tolerance drift already resolved into `recon.events` (synthesize) or
        //   `recon.alerts` (quarantine/hybrid) above. What is left here is the two writes that are
        //   NOT an adoption of the venue's number:
        //
        //     1. `balance_seed`: the FIRST SYNC, and the only place a venue cash figure enters
        //        the local book without either agreeing with it or an operator confirming it.
        //     2. `balance_roll` — the ROLL-FORWARD, applied on EVERY diffed pass thereafter, drift
        //        or no drift. It writes `expected` (the local figure with this daemon's own
        //        realized PnL since the anchor folded in) and moves the baseline to `realized_pnl`.
        //        Two things make it not an adoption: the venue's figure appears nowhere in it, and
        //        it is bit-invariant for the diff — the next pass's `expected` is unchanged by
        //        having performed it (`crates/vike-execution/src/recon/diff_tests.rs`'s
        //        `rolling_the_local_figure_forward_leaves_expected_invariant` is the identity).
        //        Equity does not move either: `Account::realized_since_balance_sync` read that PnL from
        //        the anchor until now, between passes, when the margin sweep runs. What the write BUYS
        //        is that the `balance` an operator reads and a `Snapshot` holds stays current. Applied on a
        //        DRIFT pass too, deliberately: a divergence held for an operator must not freeze it
        //        while the account keeps trading.
        //
        //   ⚠ Neither write RE-ANCHORS onto venue truth. An every-pass adopt moves the baseline to
        //   the venue's own number, so the next pass measures drift from there and a sub-threshold
        //   third-party move is absorbed again and again with nothing raised: no cumulative bound.
        //
        // - OFF (the default): the LEGACY silent authoritative seed, NOT via `Engine::apply_snapshot`
        //   (its order-reap would terminalize every live order given an otherwise-empty snapshot:
        //   `reconcile_reports`'s doc).
        //   ⚠ This path adopts the venue's figure on every pass and computes no tolerance at all,
        //   so the bound above does NOT reach it. Bounding it means gating the seed on the POLICY,
        //   which is `docs/decisions/0048-the-equity-a-strategy-sizes-against-is-capped-not-disputed.md`'s
        //   refused half; what protects a deployment on this path is
        //   `vike_config::Policy::sizing_equity_max`, the ceiling on what the figure may be USED
        //   for.
        //
        // `None` balance (not reported / fetch failed) leaves balance/mode untouched in both.
        if reconcile_balance {
            if let Some(b) = balance {
                recon.snapshot.balance = b;
            }
            if let Some(b) = balance_seed {
                let account_name = &mut self.engine_mut(index).account;
                account_name.balance = b;
                account_name.balance_mode = BalanceMode::Authoritative;
                // The figure read at `read_ms` holds the fills that reached the core before it and the pass's own
                // (`own_from` on); any other is counted the way that reads the lower equity.
                account_name.anchor_pass_balance(read_ms, own_from);
                let account = account_key;
                self.say_recon(&NoteCoreRecon::BalanceAdopted { venue, balance: b, account });
            } else if let Some(expected) = balance_roll {
                // No `balance_mode` write: `Anchored` is reachable only from an account that is
                // already `Authoritative` WITH a baseline (see `diff_balance`), so setting it here
                // would be a second, weaker copy of that rule. No ring note either: this is the
                // quiet steady state, and a per-pass note would bury the ring.
                //
                // ⚠ **DECLARED CONSEQUENCE: past a crossing under a HOLDING policy the local
                // figure FREEZES.** This arm runs on a drift pass too (a held divergence must not
                // stall equity while the account keeps trading), and it writes the LOCAL number. So
                // once a drift is standing and the policy holds it, local `balance` stays at the
                // anchor plus this daemon's own realized PnL and never converges on the venue: on a
                // downward bleed it freezes HIGH. That over-states `resolved_equity`, which is what
                // the margin-call sweep judges solvency against (it under-liquidates) and, if
                // `sizing_equity_max` is unset or above the frozen figure, what sizing multiplies
                // against. Accepted, not overlooked: the freeze is the dual of refusing to adopt an
                // unexplained figure.
                //
                // ⚠ **What ENDS it is thinner than it looks.** No runtime path calls
                // `Engine::apply_snapshot` (tests and the frozen `fixtures/r5/` replay only). An
                // operator's `Command::ConfirmReconcile` (`vike-trader trade recon confirm`,
                // `CommandWire::ReconcileConfirm`) ends a held `BalanceDrift`; until one does, the
                // freeze stands. Two drifts need no operator, under `quarantine` with nothing else
                // held for the account: a pure INCREASE on a flat book with the same venue figure on
                // two passes (`adopt_a_pure_balance_increase` folds it on its third pass, so this arm
                // sees it standing for one pass), and a move that a fill or a liquidation this book
                // refused explains (`adopt_cash_the_book_left_out`). A process RESTART re-anchors,
                // because `Account::restore` restores the anchor as `None`.
                // ⚠ Whether anything ELSE ends it on a given deployment turns on whether that
                // venue receives a live wallet frame, which is derived and gated by
                // `crates/vike-ops/tests/venues/wallet_frame_venues_gate.rs`: deliberately not
                // restated here, and not summarised into a per-venue consequence either.
                //
                // ⚠ It is not silent, but the alerting is a CEILING rather than a floor. The
                // announcer (`vike_execution::recon::ReconcileHeldAnnouncer`) warns on the pass a
                // divergence ENTERS the held set, and re-states the standing set only after
                // `HELD_SUMMARY_INTERVAL_MS` (one hour) of that ACCOUNT saying nothing at all:
                // `observe` keeps one `last_announce_ms` per account and any changed pass re-arms
                // it. So a second divergence churning on the same account more often than hourly
                // starves the summary entirely, and the standing drift is announced ONCE and then
                // never again. "Told once, then hourly" is the best case, not the guarantee.
                // Alongside it there is `sizing_equity_max` on the sizing half. Bounding the figure
                // instead would be the disputed-balance FLOOR that
                // `docs/decisions/0048-the-equity-a-strategy-sizes-against-is-capped-not-disputed.md`
                // refuses, for the reasons that record gives.
                // The LOCAL figure, what the holdings it pays whole cost since taken out (`diff_balance`'s `expected`),
                // and what it paid for moved to them (`Account::roll_local_figure`).
                self.engine_mut(index).account.roll_local_figure(expected);
            }
            // ⚠ **THE CROSSING IS THE ONE MOMENT AN OPERATOR CAN ACT ON, and under a FOLDING
            // policy it is invisible.** `vike_execution::recon::resolve`'s `BalanceDrift` arm emits the
            // correcting `Event::AccountState` and NO alert (its own
            // `balance_drift_synthesize_folds_one_account_state_no_alert` pins that), so a folding
            // policy lands the venue's figure in the book with nothing said, and this line says it.
            // A HELD drift needs no line from here: it IS an alert, and the announcer
            // (`hold_reconcile_alerts`) announces the transition and summarises the standing set.
            //
            // ⚠ **Which policies fold a `BalanceDrift` is `vike_execution::recon::mode_applies`'s
            // answer, and this comment does not repeat it.** `crates/vike-execution/src/recon/types.rs`'s
            // `hybrid_quarantines_only_no_local_origin_kinds` pins the real rule beside the code it
            // governs. This line fires on whatever `mode_applies` folds, which is deliberately
            // narrow; that narrowness is the residual, not a reason to widen the condition.
            //
            // So the condition is read off the RESOLVED alerts rather than by asking the policy a
            // second time: one authority for what happened to this divergence, and no second copy
            // of the fold rule beside it. It is ONE-SHOT, not a per-pass repetition: a folded
            // `AccountState` re-anchors the baseline through `Account::apply_account_state`, so the
            // very next pass agrees.
            if let Some((expected, venue_balance_value)) = balance_crossed
                && !recon
                    .alerts
                    .iter()
                    .any(|a| a.kind == vike_model::ReconcileDivergenceKind::BalanceDrift)
            {
                let unexplained = venue_balance_value - expected;
                // `adopted`: the pass itself took a drift that `quarantine` would otherwise hold
                // (`adopt_a_pure_balance_increase`, `adopt_cash_the_book_left_out`), so the line says
                // why instead of naming a folding policy. Same anchor and same amounts either way.
                let why = match adopted {
                    Some(BalanceAdoption::Deposit) => {
                        "the venue's cash is ABOVE the expected figure by more than the tolerance, the \
                         same figure on two passes, the book is flat and nothing else is held for this \
                         account, so the pass adopted it as a deposit (a decrease would have been held)"
                    }
                    Some(BalanceAdoption::LeftOut) => {
                        "this book refused a fill or a liquidation of this account within the last two \
                         passes and nothing else is held for it, so the pass took the venue's figure, \
                         which holds that money"
                    }
                    None => {
                        "the venue's figure was folded because this policy auto-applies BalanceDrift"
                    }
                };
                tracing::warn!(
                    target: "vike_core::recon",
                    venue = %venue,
                    account = %account_key,
                    asset = %quote_asset,
                    expected,
                    venue_balance = venue_balance_value,
                    unexplained,
                    "cash reconcile ABSORBED an unexplained balance move — {why}"
                );
                let (asset, venue_balance, account) =
                    (quote_asset, venue_balance_value, account_key);
                let note = match adopted {
                    Some(BalanceAdoption::Deposit) => NoteCoreRecon::BalanceAbsorbedDeposit {
                        venue,
                        asset,
                        unexplained,
                        venue_balance,
                        expected,
                        account,
                    },
                    Some(BalanceAdoption::LeftOut) => NoteCoreRecon::BalanceAbsorbedLeftOut {
                        venue,
                        asset,
                        unexplained,
                        venue_balance,
                        expected,
                        account,
                    },
                    None => NoteCoreRecon::BalanceAbsorbed {
                        venue,
                        asset,
                        unexplained,
                        venue_balance,
                        expected,
                        account,
                    },
                };
                self.say_recon(&note);
            }
        } else if let Some(b) = balance {
            recon.snapshot.balance = b;
            let account_name = &mut self.engine_mut(index).account;
            account_name.balance = b;
            account_name.balance_mode = BalanceMode::Authoritative;
            // Equity reads the realized PnL since this figure (`Account::realized_since_balance_sync`) and what
            // it paid for (`Account::paid_at_balance_sync`). `diff_balance` never runs on this path, and a flag
            // change needs a restart, which clears the realized anchor.
            account_name.anchor_pass_balance(read_ms, own_from);
            let account = account_key;
            self.say_recon(&NoteCoreRecon::BalanceSeeded { venue, balance: b, account });
        }
    }

    /// The held-alert step of [`Self::reconcile_reports`], after the event fold: the announcer's
    /// transitions for this ACCOUNT's held set, then the store/refresh loop over `reconcile_alerts`
    /// ([`Self::file_held_alert`]). The transitions are returned so the pass line can ask `silent()`.
    ///
    /// How often: once per delivered reconcile pass, from `reconcile_reports`.
    fn hold_reconcile_alerts(
        &mut self,
        venue: vike_model::Venue,
        account_key: AccountRef,
        alerts: Vec<vike_execution::recon::ReconAlert>,
        cover: reconcile_pass::ReconcilePassCover,
        streak: vike_execution::recon::ReconcileStreak,
        unread: Vec<vike_marketdata::Symbol>,
    ) -> vike_execution::recon::ReconcileHeldTransitions {
        // Stamp this pass FIRST: rows raised below carry `seq`; the closing prune drops the covered rest.
        let seq = self.open_reconcile_pass(account_key, cover, streak, unread);
        // ⚠ A HELD divergence is a STATE, not an EVENT: what is logged is the TRANSITIONS of this
        // ACCOUNT's held set (the identity, the summary cadence and the argument for both are
        // `vike_execution::recon::ReconcileHeldAnnouncer`'s). A warn per alert per pass was, under
        // `quarantine`, 396 identical WARN lines on 2026-08-25, all one bybit `PositionOnlyExternal`.
        // Nothing about what folds, what holds, which alerts are STORED, their confirm ids or the
        // published snapshot changes here; only which of them reach the log.
        //
        // ⚠ **ACCOUNT's, not VENUE's.** A pass runs per account, so one exchange arrives here as N
        // calls, each carrying only its own account's raised set, and `observe` REPLACES its key's set
        // with what it is handed. Keyed by venue, leg i+1 erases leg i: 49 of 50 accounts' parked
        // alerts are reported CLEARED (the good-news line) while they are still held, all 50 are
        // re-announced as new on the next pass, and the backlog summary can never fire because the
        // venue's set never sits still (`crates/vike-execution/src/recon/held.rs`'s module doc).
        let raised: std::collections::BTreeSet<vike_execution::recon::ReconcileHeldId> = alerts
            .iter()
            .map(|a| {
                vike_execution::recon::ReconcileHeldId::new(
                    venue.word(),
                    account_key,
                    a.kind,
                    a.dedup_key.as_deref(),
                    a.identity_detail.as_deref().unwrap_or(&a.detail),
                    &a.proposed_events,
                )
            })
            .collect();
        let transitions =
            self.cold.reconcile_announce.observe(account_key, self.hot.engine.now_ms, raised);
        for id in &transitions.cleared {
            recon_held::info_cleared(id);
        }
        if let Some(summary) = &transitions.summary {
            recon_held::warn_summary(venue.word(), account_key, summary);
        }
        for a in alerts {
            // This alert's ANNOUNCEMENT identity, built as `raised` above builds it. Its row stores it
            // (`ReconcileHeldAlert::identity`) and `confirm_reconcile` forgets that stored value, so a
            // confirmed-then-recurring divergence cannot be announced under a second key.
            let ident = vike_execution::recon::ReconcileHeldId::new(
                venue.word(),
                account_key,
                a.kind,
                a.dedup_key.as_deref(),
                a.identity_detail.as_deref().unwrap_or(&a.detail),
                &a.proposed_events,
            );
            let announce = transitions.newly_held.contains(&ident);
            self.file_held_alert(venue, account_key, a, ident, announce, seq, false);
        }
        // A covered kind this pass did not raise has gone away: not confirmable (`reconcile_pass`'s module doc).
        self.prune_stale_reconcile(account_key);
        transitions
    }

    /// File ONE held alert in the store: refresh the row that already holds its identity, or add a new
    /// one under its confirm id, and say so once when `announce` (the announcer's verdict, computed by
    /// the caller from the SAME [`vike_execution::recon::ReconcileHeldId`]). Shared by the pass ([`Self::hold_reconcile_alerts`])
    /// and the divergences raised between passes ([`Self::hold_nothing_to_reduce`], [`Self::hold_unproven_fills`]), so
    /// they cannot file a row differently. `seq` is the sequence the row carries (`reconcile_pass`'s freshness).
    ///
    /// ⚠ It stays in this file, its ring note, WARN and insert in that order:
    /// `crates/vike-core/tests/wiring/held_divergence_is_visible_gate.rs` reads this file's text.
    ///
    /// How often: once per alert a delivered reconcile pass holds, and once per divergence raised between passes
    /// (`hold_nothing_to_reduce`, `hold_unproven_fills`).
    fn file_held_alert(
        &mut self,
        venue: vike_model::Venue,
        account_key: AccountRef,
        a: vike_execution::recon::ReconAlert,
        ident: vike_execution::recon::ReconcileHeldId,
        announce: bool,
        seq: u64,
        between_passes: bool,
    ) {
        // ⚠ A recurring divergence REFRESHES its held row in place (same confirm id, freshened
        // payload), so a pass adds NO new alert row for something already held and ONE
        // `Command::ConfirmReconcile` resolves it: a row per pass grew the store for as long as
        // nothing healed the divergence (`ReconcileHeldAlert::identity` has the the CI box measurement).
        // A genuinely different divergence still gets its own row and its own id; that is what
        // `vike_execution::recon::ReconcileHeldId` is for.
        //
        // ⚠ **This match is per ACCOUNT because `ident` carries one.** A `dedup_key` names an
        // instrument and a side (`position:BTCUSDT:Both`), never a book, so without the account
        // fifty accounts holding one divergence have FIFTY EQUAL identities: the first account's
        // row absorbs all fifty (its `detail`/`proposed_events` refreshed below with whichever leg
        // ran last, its `route_key` still naming the first account), 49 accounts get no row and no
        // confirm id, and the one confirm folds another account's synthesized fills into the first
        // account's book.
        let existing =
            self.cold.reconcile_alerts.iter().find(|(_, h)| h.identity == ident).map(|(&id, _)| id);
        if let Some(id) = existing {
            // A refreshed row is normally an ALREADY-announced identity, so this is silent. It
            // can only be `true` if the announcer forgot the identity (an operator confirm)
            // while the row survived — which is news by construction, and is announced against
            // the row's EXISTING confirm id rather than a fabricated one.
            if announce {
                recon_held::warn_newly_held(id, &ident, &a.detail);
            }
            let held = self.cold.reconcile_alerts.get_mut(&id).expect("found above");
            // ⚠ The payload is refreshed UNCONDITIONALLY, but the ring note is gated on the
            // operator-facing TEXT alone. `resolve`'s synthesized position legs bake the pass
            // clock into their `ts`/`trade_id`/`order_client_id`
            // (`vike_execution::recon::resolve`'s `synth_position_legs`), so `proposed_events`
            // differs on EVERY pass for an unchanged divergence: in the note condition it
            // would repeat the note every pass and flush real events out of the bounded
            // recent-events ring. Refreshing the payload anyway is the point: a confirm must
            // fold the LATEST view of the divergence, not one from hours ago.
            let detail_changed = held.detail != a.detail;
            held.detail = a.detail;
            held.detail_says = a.detail_says;
            held.proposed_events = a.proposed_events;
            held.recover_orders = a.recover_orders;
            held.orphan_position = a.orphan_position;
            held.raised_sequence = seq;
            held.filed_between_passes = between_passes;
            held.confirm_refused = a.confirm_refused;
            held.reported_order = a.reported_order;
            held.resize_from = a.resize_from;
            held.read_symbol = a.read_symbol;
            if detail_changed {
                let (kind, account) = (a.kind, account_key);
                self.say_recon(&NoteCoreRecon::AlertRefreshed { id, kind, account });
            }
            return;
        }
        // The id is the identity's digest, stable across a restart (`ReconcileHeldId::confirm_id`); no row
        // holds THIS identity (`existing`), so an occupied id is a 48-bit collision: probe on.
        let mut id = ident.confirm_id();
        while self.cold.reconcile_alerts.contains_key(&id) {
            id = (id + 1) & vike_execution::recon::CONFIRM_ID_MASK;
        }
        // The raise SITE `crates/vike-core/tests/wiring/held_divergence_is_visible_gate.rs` anchors on: this note's
        // variant, then the announcement below, then the insert. On a venue with one account its `account` is the
        // venue id, as every other `account` field on this path is.
        if self.keeps_recent() {
            let (kind, detail, account) = (a.kind, a.detail.clone(), account_key);
            self.say_recon(&NoteCoreRecon::AlertHeld { id, kind, detail, account });
        }
        // Say so where an operator can read it: `say_recon` writes the in-memory ring, which is
        // reachable only through the control channel, and that channel is OFF on the shipped
        // daemon unless an operator turns it on. Measured on the CI box, 2026-08-24:
        // `reconcile pass folded venue=bybit events=0 alerts=2` every 60s for hours, zero WARN
        // lines, no way to learn WHICH two divergences were held.
        //
        // ⚠ A per-BOUNDARY line, not a per-message one, so it does not violate the hot-fold logging
        // rule (`crates/vike-core/CLAUDE.md`): a reconcile pass runs on the interval cadence, and a
        // HELD divergence is a fault transition, the class that rule says to instrument. Raising is
        // `warn` because it needs an operator.
        //
        // ⚠ ONLY on the pass the divergence ENTERS the held set (`announce`, the announcer's
        // verdict): unconditional, it fired every 60s forever under `quarantine` for a divergence
        // nothing heals (the CI box: 396 lines in a day for ONE bybit `PositionOnlyExternal`), burying a
        // NEW divergence under copies of an old one. The backlog stays visible through the
        // announcer's periodic summary, and a divergence going away is announced too.
        if announce {
            recon_held::warn_newly_held(id, &ident, &a.detail);
        }
        self.cold.reconcile_alerts.insert(
            id,
            ReconcileHeldAlert {
                venue,
                route_key: account_key,
                kind: a.kind,
                detail: a.detail,
                detail_says: a.detail_says,
                proposed_events: a.proposed_events,
                recover_orders: a.recover_orders,
                orphan_position: a.orphan_position,
                confirm_refused: a.confirm_refused,
                reported_order: a.reported_order,
                resize_from: a.resize_from,
                read_symbol: a.read_symbol,
                identity: ident,
                raised_sequence: seq,
                filed_between_passes: between_passes,
            },
        );
    }

    /// **The unreconciled venue's witness: a reduce-only close the VENUE refused with "nothing to
    /// reduce" (`RejectCause::NothingToReduce`) is held for the operator as an `OrphanLocalPosition`.**
    ///
    /// A venue whose reconcile leg has not compared the book yet (dukascopy before its first pass, or with
    /// reconciliation off, or on a jar that cannot answer the question: `VenueWiring::SidecarExecutionReconcile`)
    /// has nothing that compares the book with the venue, so a position the venue closed without telling the node (a
    /// stop-loss that fired after a sidecar restart, a close made in the platform, a close during a
    /// session loss) stays in the book and counts against the exposure ceilings until a pass raises it or an
    /// account cycle drops the whole engine. The venue's refusal of the flatten is the first moment anything says so;
    /// the engine parks it (`Engine::take_nothing_to_reduce`, from the `OrderRejected` arm of
    /// the fold) and THIS sweep, on the stuck-order clock (`TimerKind::StuckSweep`), holds it.
    ///
    /// ⚠ Nothing runs on the per-message fold or in `dispatch`: the fold's only part is the one cold
    /// `OrderRejected` arm that already records the refusal's reason, and this sweep is a timer arm.
    /// A core without the watchdog armed (`submit_ack_timeout` unset, a replay core) leaves the claims
    /// parked and raises nothing.
    ///
    /// ⚠ **It HOLDS and folds NOTHING, under every policy.** No `ReconcilePolicy` reaches this sweep (the
    /// policy rides inside a pass), and none could widen it: the only fold is the operator's own
    /// `recon confirm`, which drops the local position at its own average price with zero PnL
    /// (`drop_orphan_position`) and refuses when the quantity moved. That is decision 0043's rollout
    /// rule kept to the letter: this is not a `PositionDrift` and writes no position size.
    ///
    /// The held row is the ordinary `OrphanLocalPosition` of a pass (`orphan_local_position_alert`):
    /// the same `position:{symbol}:{side}` identity, so a venue that DOES reconcile has the row
    /// refreshed by its next pass, or pruned by it when the pass reads its symbol and does not raise it.
    /// A claim for a position the book no longer holds (a strategy or an operator closed it first) raises
    /// nothing. It does not survive a restart: the next refused close raises it again.
    ///
    /// How often: once per stuck-order sweep (`TimerKind::StuckSweep`, half of `submit_ack_timeout`); never on a
    /// core without that timeout.
    #[cold]
    #[inline(never)]
    pub(crate) fn hold_nothing_to_reduce(&mut self) {
        for index in 0..=self.hot.extra_engines.len() {
            let claims = self.engine_mut(index).take_nothing_to_reduce();
            // A STOPPED account's engine (decision 0169) is the operator's to close; its claim is moot.
            if claims.is_empty() || self.is_retired(index) {
                continue;
            }
            let (venue, account_key) = {
                let e = self.engine(index);
                (e.venue, e.route_key)
            };
            for claim in claims {
                // The buckets the refused order meant to reduce: this symbol, held on the side the
                // order opposes. A hedge book has up to two; a one-way book has one.
                let mut held: Vec<(vike_model::events::PositionSide, f64)> = self
                    .engine(index)
                    .account
                    .positions
                    .iter()
                    .filter(|((k, _), p)| {
                        k.venue == venue
                            && k.symbol == claim.symbol
                            && p.size != 0.0
                            && vike_model::is_reducing_direction(claim.side, p.size)
                    })
                    .map(|((_, side), p)| (*side, p.size))
                    .collect();
                if held.is_empty() {
                    let (symbol, account) = (claim.symbol, account_key);
                    let order = self.name_of_key(claim.order_client_id);
                    self.say_recon(&NoteCoreRecon::NothingToReduce {
                        venue,
                        symbol,
                        order,
                        account,
                    });
                    continue;
                }
                // BOTH, LONG, SHORT: the words' order is the variants' own
                held.sort_by_key(|(side, _)| *side as u8);
                for (side, local_quantity) in held {
                    let alert = vike_execution::recon::orphan_local_position_alert(
                        &claim.symbol,
                        side,
                        local_quantity,
                        &vike_execution::recon::NoteExecutionRecon::NothingToReduce {
                            venue,
                            symbol: claim.symbol,
                            side,
                            local: local_quantity,
                            order: self.name_of_key(claim.order_client_id),
                        },
                    );
                    let ident = vike_execution::recon::ReconcileHeldId::new(
                        venue.word(),
                        account_key,
                        alert.kind,
                        alert.dedup_key.as_deref(),
                        alert.identity_detail.as_deref().unwrap_or(&alert.detail),
                        &alert.proposed_events,
                    );
                    let now = self.hot.engine.now_ms;
                    let announce =
                        self.cold.reconcile_announce.raise(account_key, now, ident.clone());
                    // The pass the account last had, if any: a later pass that reads its symbol and does not
                    // raise this row prunes it (every pass judges an orphan), as the venue's own report contradicting
                    // the claim.
                    let seq = self.cold.reconcile_pass.get(&account_key).map_or(0, |m| m.sequence);
                    self.file_held_alert(venue, account_key, alert, ident, announce, seq, true);
                }
            }
        }
        self.hot.dirty = true;
    }

    /// **A fill that cannot be proven new is held for the operator, never booked.** The account refuses a fill
    /// that states NO timestamp, under an id its windowed ledger does not hold, once that ledger holds a floor
    /// (`vike_execution::account::fill_window`: a bounded `Snapshot` left older ids out, so the fill may be one of those
    /// sent again), and the engine parks it (`Engine::take_unproven_fills`). THIS takes the parked fills
    /// of every engine and holds each as a `MissingFill` row carrying the fill, the posture of every held
    /// divergence: visible, and folding nothing under any policy. An operator's `recon confirm` of the row is
    /// refused in words, because the engine would drop the fill (`fill_drop_reason`); a later delivery of the
    /// same fill WITH a stamp the window vouches for books it and clears the row (`clear_folded_missing_fills`).
    /// Called after every pass's event fold (a pass's own `hybrid` fold of such a fill is refused and parked the
    /// same way) and on the stuck-order clock beside [`Self::hold_nothing_to_reduce`]. One `is_empty` per engine
    /// while nothing is parked.
    ///
    /// How often: once per delivered reconcile pass and once per stuck-order sweep (`TimerKind::StuckSweep`).
    #[cold]
    #[inline(never)]
    pub(crate) fn hold_unproven_fills(&mut self) {
        for index in 0..=self.hot.extra_engines.len() {
            let fills = self.engine_mut(index).take_unproven_fills();
            if fills.is_empty() || self.is_retired(index) {
                continue;
            }
            let (venue, account_key) = {
                let e = self.engine(index);
                (e.venue, e.route_key)
            };
            for fill in fills {
                let note = vike_execution::recon::NoteExecutionRecon::UnprovenFill {
                    trade: fill.trade_id.to_string(),
                    venue,
                    symbol: fill.symbol,
                    side: fill.side,
                    qty: fill.last_qty,
                    px: fill.last_price,
                };
                let alert = vike_execution::recon::ReconAlert {
                    kind: vike_model::ReconcileDivergenceKind::MissingFill,
                    detail: note.to_string(),
                    detail_says: note.kept(),
                    dedup_key: Some(format!("unproven-fill:{}", fill.trade_id)),
                    read_symbol: Some(fill.symbol),
                    proposed_events: vec![vike_model::events::Event::Fill(fill)],
                    recover_orders: Vec::new(),
                    identity_detail: None,
                    orphan_position: None,
                    confirm_refused: false,
                    reported_order: None,
                    resize_from: None,
                };
                let ident = vike_execution::recon::ReconcileHeldId::new(
                    venue.word(),
                    account_key,
                    alert.kind,
                    alert.dedup_key.as_deref(),
                    alert.identity_detail.as_deref().unwrap_or(&alert.detail),
                    &alert.proposed_events,
                );
                let now = self.hot.engine.now_ms;
                let announce = self.cold.reconcile_announce.raise(account_key, now, ident.clone());
                let seq = self.cold.reconcile_pass.get(&account_key).map_or(0, |m| m.sequence);
                self.file_held_alert(venue, account_key, alert, ident, announce, seq, true);
            }
            self.hot.dirty = true;
        }
    }

    /// Fold-thread handling of `Command::ConfirmReconcile`: operator approval of one held
    /// Quarantine/Hybrid-quarantined alert. Takes the row out of the held store first, so a re-confirm
    /// of the same id hits the unknown-id no-op below, then folds each of its `proposed_events` through
    /// [`Self::publish_reconciled`], which lands in the SAME [`Self::publish_to`] real venue events (and
    /// a Synthesize-mode reconcile pass) use, so a confirmed alert folds byte-identically to what an
    /// immediate Synthesize would have produced. An unknown id (never held, already confirmed, or a
    /// replayed command from a prior process run: see [`Command::ConfirmReconcile`]'s doc) is surfaced
    /// to the recent-events ring rather than silently dropped or panicking.
    ///
    /// The operator's production door is `CommandWire::ReconcileConfirm` (`vike-trader trade recon
    /// confirm <id>`). An `OrphanLocalPosition` row proposes no events: its confirm DROPS the local
    /// position through [`Self::drop_orphan_position`], which books nothing but a zero-PnL close.
    /// So does a `PositionDrift` whose venue row is flat and unpriced, which `resolve` holds under
    /// EVERY policy (`unpriced_position_hold`): closing it at the row's `0.0` price would book the
    /// whole position as a loss. A held row with a NON-flat unpriced venue row
    /// (`ReconcileHeldAlert::confirm_refused`) books nothing at all and says so. A PRICED position row folds its
    /// legs (the book its pass compared, resized to the venue's figure, netted against no missed fill) only while
    /// the book still holds that quantity (`ReconcileHeldAlert::resize_from`), and refuses once it moved. Folded, it
    /// supersedes the held missed fills that figure already holds (`supersede_missed_fills`), and a later confirm of
    /// one of those is refused in words.
    ///
    /// A confirm that reaches the fold writes a `Snapshot` at once, as a folding pass does (`reconcile_reports`): the held
    /// row it folds is in no `Snapshot`, and a crash restore whose base `Snapshot` lies between the row's two sightings
    /// re-runs its second pass with an empty streak, holds nothing, and would replay this confirm as an unknown id.
    ///
    /// ⚠ **This is the RETURN leg of the reconcile round trip, and it routes on
    /// [`ReconcileHeldAlert::route_key`] — the key the raising pass resolved — not on `held.venue`.**
    /// The two are equal for a venue's sole account, so the wrong one would look right and
    /// stay right until a second account of one exchange existed, at which point an operator's
    /// approval would fold synthesized fills and position deltas into the FIRST account's book.
    /// `held.venue` keeps the operator-facing label in the notes below, which is what an operator
    /// asked about.
    ///
    /// How often: once per operator confirm (`Command::ConfirmReconcile`).
    pub(crate) fn confirm_reconcile(&mut self, id: u64) {
        let Some(held) = self.cold.reconcile_alerts.shift_remove(&id) else {
            // A missed fill a position confirm superseded (`supersede_missed_fills`): its fill is in the book already.
            if let Some(&(by, account)) = self.cold.reconcile_superseded.get(&id) {
                let kind = vike_model::ReconcileDivergenceKind::MissingFill;
                let why = NoteCoreReconWhy::Superseded { by };
                reconcile_pass::log_confirm(true, id, account, kind, &why.to_string());
                self.say_recon(&NoteCoreRecon::ConfirmRefused { id, kind, why, account });
                return;
            }
            self.say_recon(&NoteCoreRecon::ConfirmUnknownId { id });
            tracing::warn!(
                target: reconcile_pass::CONFIRM_VERDICT_TARGET, id,
                "reconcile confirm REFUSED: unknown id"
            );
            return;
        };
        // Drop this divergence's ANNOUNCEMENT identity with its row (the SAME key the row was stored
        // under, so the two cannot fall out of step). If the confirm did not resolve the divergence (the
        // venue keeps reporting it), the next pass re-raises a fresh row, and without this it would do so
        // in SILENCE, leaving the operator to believe an action took that did not. Logging only.
        self.cold.reconcile_announce.forget(&held.identity);
        // Re-validate against the account's LATEST pass before anything folds (`reconcile_pass`).
        if self.refuse_stale_confirm(id, &held) {
            return;
        }
        // A row `resolve` held for want of a usable venue price (`unpriced_position_hold`) that no
        // local price can stand in for: the confirm books NOTHING. The row is removed like any
        // confirmed one, and the next pass re-raises it while the venue row stays unpriced (the
        // announcement was forgotten above, so it is re-announced too).
        if held.confirm_refused {
            let (kind, detail, account) = (held.kind, held.detail.clone(), held.route_key);
            self.say_recon(&NoteCoreRecon::ConfirmRefusedUnpriced { id, kind, detail, account });
            // The ring note alone is not findable once it rolls out; the verdict goes to the log too.
            reconcile_pass::log_confirm(
                true,
                id,
                held.route_key,
                held.kind,
                "the venue row is unpriced and not flat: nothing booked",
            );
            return;
        }
        let Some(index) = self.engine_index_for_route_key(held.route_key) else {
            // No engine answers this row's account. A stopped account's rows leave with it
            // (`drop_held_reconcile_of`), so this should not happen; surface it rather than silently
            // dropping the operator-approved events.
            // ⚠ BOTH: `venue` is the operator-facing exchange label and `account` the ACCOUNT the approved
            // events were meant for: on a two-account box the venue alone cannot say which book was lost.
            let (venue, account) = (held.venue, held.route_key);
            self.say_recon(&NoteCoreRecon::ConfirmNoEngine { id, venue, account });
            let why = "no engine for the account";
            reconcile_pass::log_confirm(true, id, held.route_key, held.kind, why);
            return;
        };
        // A priced position row's legs resize the book its pass compared to the venue's figure
        // (`ReconAlert::resize_from`). Onto a book that moved since (a strategy fill, a confirmed missed fill, a fill the
        // pass booked) they land off that figure, and the venue's own figure has moved with any fill it saw, so neither
        // the old legs nor a resize to the old figure is right: nothing folds, and the next pass raises the row again
        // against the book as it is, as `drop_orphan_position` refuses a moved quantity. A netted row folds nothing, so
        // there is nothing to refuse: its confirm acknowledges it.
        if let Some(from) = &held.resize_from
            && !held.proposed_events.is_empty()
        {
            let engine = self.engine(index);
            let key =
                (engine.instrument(vike_marketdata::Symbol::new(&from.symbol)), from.position_side);
            let now = engine.account.positions.get(&key).map_or(0.0, |p| p.size);
            if (now - from.local_quantity).abs()
                > vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE
            {
                let why = NoteCoreReconWhy::ResizeMoved {
                    symbol: key.0.symbol,
                    side: from.position_side,
                    now,
                    saw: from.local_quantity,
                };
                let (kind, account) = (held.kind, held.route_key);
                reconcile_pass::log_confirm(true, id, account, kind, &why.to_string());
                self.say_recon(&NoteCoreRecon::ConfirmRefused { id, kind, why, account });
                return;
            }
        }
        // A proposed fill the fold would DROP (a symbol the engine does not trade, an unknown contract kind or
        // quote currency, no rate yet, a non-finite number, another venue, a trade id already folded) must not
        // read "applied" (polymarket's wallet tokens, the CI box 2026-11-10): `fill_drop_reason` asks the fold's own
        // guards first, and the row is refused whole, in words.
        let engine = self.engine(index);
        let refusal = held.proposed_events.iter().find_map(|event| match event {
            vike_model::events::Event::Fill(f) => engine.fill_drop_reason(f).map(|r| (f.symbol, r)),
            _ => None,
        });
        if let Some((symbol, reason)) = refusal {
            let why = NoteCoreReconWhy::FillWouldDrop { symbol, reason };
            let (kind, account) = (held.kind, held.route_key);
            reconcile_pass::log_confirm(true, id, account, kind, &why.to_string());
            self.say_recon(&NoteCoreRecon::ConfirmRefused { id, kind, why, account });
            return;
        }
        // A position row's legs move the book by no trade the venue proves (a withdrawal, a deposit, a hand trade), so the
        // venue's figure may hold what each moved or not: each is counted the way that reads the lower equity, except the
        // share of it the first sync's figure paid for (`ReconcilePassMark::position_holds`, spent here;
        // `Account::keep_unproven_in_figure`).
        use vike_model::ReconcileDivergenceKind::{
            OrphanLocalPosition, PositionDrift, PositionOnlyExternal,
        };
        let position_row =
            matches!(held.kind, PositionOnlyExternal | PositionDrift | OrphanLocalPosition);
        // The fold's verdict is read back too, so no drop the guards above did not foresee reads "applied".
        let (mut fills, mut dropped_fills) = (0usize, 0usize);
        for event in held.proposed_events {
            let leg = match &event {
                vike_model::events::Event::Fill(f) if position_row => Some(f.symbol),
                _ => None,
            };
            let before = leg.map(|symbol| {
                let engine = self.engine(index);
                let account = &engine.account;
                let gap = account.paid_shortfall_of(symbol);
                (account.figure_mark(), book_net(engine, symbol), (account.fills_noted(), gap))
            });
            let is_fill = matches!(event, vike_model::events::Event::Fill(_));
            let fold = self.publish_reconciled(index, event);
            if is_fill {
                fills += 1;
                dropped_fills += usize::from(fold == vike_execution::EventBusFold::Dropped);
            }
            if let (Some(symbol), Some((mark, before, (from_seq, gap)))) = (leg, before)
                && fold == vike_execution::EventBusFold::Applied
            {
                let grew = book_net(self.engine(index), symbol).abs() - before.abs();
                let paid_part = self.spend_position_hold(held.route_key, symbol, grew);
                let account = &mut self.engine_mut(index).account;
                // The book now holds what the held row reported: what the shortfall took out is out of the mark.
                account.settle_confirmed_leg(symbol, from_seq, gap);
                account.keep_unproven_in_figure(mark, paid_part);
            }
        }
        // Order-loss recovery: re-register any venue orders local state lost (recon JournalDivergence).
        // INSERT-ONLY seed straight into the routed engine's registry — NOT the event fold (a
        // lifecycle event for an unknown order client id is dropped), so this cannot ride `proposed_events`.
        let reregistered = if held.recover_orders.is_empty() {
            0
        } else {
            let n = self.engine_mut(index).reregister_orders(&held.recover_orders);
            // The client hears where they rest too (`announce_recovered_orders`).
            self.announce_recovered_orders(index, &held.recover_orders);
            n
        };
        // `OrphanLocalPosition` (the venue never reported a position local holds), or a
        // `PositionDrift` on a flat unpriced venue row: the operator's confirm DROPS the local row; a
        // spot wallet holding less than the book: it SHRINKS the row to the wallet's figure.
        // Nothing else in `proposed_events` folds for these.
        let dropped = held.orphan_position.as_ref().map(|o| self.drop_orphan_position(index, o));
        // Mirror reconcile_reports: drain any events an in-process client synthesized from the
        // now-folded fills.
        self.pump_client();
        // The book holds the venue's figure now: the held missed fills that figure already counts go with this row.
        if let Some(from) = &held.resize_from {
            self.supersede_missed_fills(index, id, held.route_key, from, held.raised_sequence);
        }
        // ⚠ `[account …]` on both: a confirm FOLDS into one book, and at fifty accounts of one
        // exchange the kind and the detail can be identical across all of them — the account is
        // the only thing on the line that says which book just moved. It is `held.route_key`
        // rather than a re-derivation, i.e. the key the RAISING pass resolved and the same one
        // `engine_index_for_route_key` was just handed above. Equal to the venue on a venue with one
        // account.
        // `drop_orphan_position`'s refusal is typed (`RefusalCoreOrphanDrop`): that is a refusal, not a fold.
        let partly = (dropped_fills > 0)
            .then_some(NoteCoreReconOutcome::PartlyBooked { dropped: dropped_fills, fills });
        let refused = partly.is_some() || dropped.as_ref().is_some_and(Result::is_err);
        let dropped = dropped.map(|said| {
            said.unwrap_or_else(|refusal| NoteCoreReconOutcome::DropRefused { refusal })
        });
        let outcome = partly.or(dropped);
        let logged = outcome.as_ref().map(ToString::to_string);
        let logged = logged.as_deref().unwrap_or("folded what the row proposed");
        reconcile_pass::log_confirm(refused, id, held.route_key, held.kind, logged);
        let (kind, detail, account) = (held.kind, held.detail, held.route_key);
        let note = match (reregistered, outcome) {
            (0, None) => NoteCoreRecon::ConfirmApplied { id, kind, detail, account },
            (0, Some(outcome)) => {
                NoteCoreRecon::ConfirmAppliedWith { id, kind, detail, outcome, account }
            }
            (reregistered, None) => NoteCoreRecon::ConfirmAppliedReregistered {
                id,
                kind,
                detail,
                reregistered,
                account,
            },
            (reregistered, Some(outcome)) => NoteCoreRecon::ConfirmAppliedReregisteredWith {
                id,
                kind,
                detail,
                reregistered,
                outcome,
                account,
            },
        };
        self.say_recon(&note);
        // A replay cannot re-derive this fold (this fn's doc): checkpoint it, once the mount heard its fills.
        self.write_snap_after_delivery(self.hot.engine.now_ms);
    }
}

/// The book's net size on `symbol` (its hedge sides summed), the figure a venue's position row states.
///
/// How often: once per position a delivered reconcile pass or an operator's confirm weighs.
fn book_net<C: ExecutionClient>(engine: &Engine<C>, symbol: vike_marketdata::Symbol) -> f64 {
    let positions = engine.account.positions.iter();
    positions.filter(|((k, _), _)| k.symbol == symbol).map(|(_, p)| p.size).sum()
}

/// Whether the divergence `d` is the one the alert `a` holds: the same kind and the same row. An orphan position's
/// alert names its row by `orphan_position`, every other by its identity detail (its id rendered by `sessions`, the
/// table its key is of); a cash alert has none (one figure a pass).
///
/// How often: once per alert and remaining divergence of a reconcile pass that booked or folded a fill
/// (`drop_what_the_booking_explains`).
fn raises_the_row_of(
    d: &vike_execution::recon::ReconcileDivergence,
    a: &vike_execution::recon::ReconAlert,
    sessions: &dyn vike_model::orders::client_id::OrderSessionsRender,
) -> bool {
    if d.kind() != a.kind {
        return false;
    }
    match (d, &a.orphan_position) {
        (
            vike_execution::recon::ReconcileDivergence::OrphanLocalPosition {
                symbol,
                position_side,
                ..
            },
            Some(o),
        ) => *symbol == o.symbol && *position_side == o.position_side,
        _ => a.identity_detail.as_ref().is_none_or(|id| *id == d.identity_detail(sessions)),
    }
}

/// What `reconcile_compute` decided about the balance, handed to `apply_reconcile_balance`: the three
/// `vike_execution::recon::ReconcileBalanceCheck` outcomes as Copy values, so no borrow of the pass's local view
/// outlives `resolve`. All three are `None` when `reconcile_balance` is off.
struct BalancePlan {
    /// `ReconcileBalanceCheck::Adopt` — the FIRST SYNC figure.
    seed: Option<f64>,
    /// `ReconcileBalanceCheck::Anchored`'s `expected` — the ROLL-FORWARD figure.
    roll: Option<f64>,
    /// `(expected, venue_balance)` of a beyond-tolerance `BalanceDrift`, for the crossing line.
    crossed: Option<(f64, f64)>,
    /// The pass itself took that drift, where the policy would otherwise have held it: only the wording
    /// of the crossing line differs.
    adopted: Option<BalanceAdoption>,
}

/// Why a pass took a `BalanceDrift` a holding policy would have held.
#[derive(Clone, Copy)]
enum BalanceAdoption {
    /// `CoreThread::adopt_a_pure_balance_increase`.
    Deposit,
    /// `CoreThread::adopt_cash_the_book_left_out`.
    LeftOut,
}
