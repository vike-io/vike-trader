//! The root page of a mount's CLOSED TRADES: their contract, below. The code is two files:
//! `crates/vike-core/src/runtime/hot/closed_trades.rs` (the booking of every fill delivered to a mount:
//! `book_closed_trade`, `bar_of`) and `crates/vike-core/src/runtime/cold/closed_trades.rs` (the archive, the
//! ledger a mount comes up with, the rows a `Snapshot` carries, the journal's waiting ledgers and a restart's tail,
//! the forced closes booked as liquidations, and the types `TradeClosedMountArchive`, `TradeClosedPendingLedger`
//! and `TradeClosedLiquidation`).
//!
//! A live mount's CLOSED TRADES (decision 0271 item 8): the rows `vike_model::OrderBroker::closed_trades` answers on a
//! paper, demo or live mount, booked by the simulator's own ledger
//! (`crates/vike-trade-ledger/src/lib.rs`'s `TradeClosedLedger`) with the simulator's own call
//! (`crates/vike-simulator/src/engine/sim_broker/fills.rs`'s `fold_fill`: `apply(&fill, "", bar, value, 1.0)`), so a
//! backtest and a mount cannot disagree about what a closed trade is.
//!
//! # What is booked, and when
//!
//! Every fill DELIVERED to a mount (`CoreThread::dispatch_applied_fills`: a fill of an order that mount minted),
//! BEFORE its `on_fill` runs, so a fill's rows are in the ledger when the strategy hears that fill. The fill is
//! the one the strategy hears: its commission in the money the contract settles in
//! (`vike_execution::Account::commission_in_settle`), as the simulator states its commission. The value is the one the
//! account books the fill's P&L with (`vike_execution::Account::contract_value_of`); on an account that holds a
//! foreign-quoted symbol it is what the account folded THIS fill with, and the commission the commission it booked
//! (`AppliedFill::fx`, both in the account's currency), the pair the mount's own ledger takes. On an inverse
//! contract the rows are in the settle coin, as the backtest's are. A commission correction is not booked (a row keeps
//! the commission its fill came with).
//!
//! **A FORCED CLOSE of a position a mount holds is booked too, as a LIQUIDATION** ([`CoreThread::book_liquidation`]):
//! the venue's own (`Event::PositionLiquidated`, which folds into the account with no fill a mount hears), a close the
//! account-wide margin call released, and a leg of the operator's account Flatten or of the panic button (`MarketExit`,
//! which expands to Flatten legs); the last three are orders no mount minted, remembered by number
//! ([`CoreThread::note_forced_closes`], `CoreCold::liquidation_order_client_ids`). Each closes the position the
//! strategy reads through `OrderBroker::position`, so a ledger that left them out would hold lots the account no longer
//! holds, and the next opposite fill would book a close of them where the backtest, which books its own liquidations
//! (the simulator's ledger takes every fill of the run), opens a trade. It is booked into the mounts whose ledger holds
//! lots of the liquidated symbol on the liquidated engine, oldest mount first, each up to what it holds, at the
//! liquidation price. **For one event the mounts take what the ACCOUNT booked for it, as of its fold**: the quantity
//! it closed and the commission it charged (the venue's own: `vike_execution::Engine::take_applied_liquidation`, the
//! frame's quantity clamped to what the account held and its fee as the account converted it or left it out), so an
//! event the account booked nothing for books nothing in any mount. Every holder but the last takes
//! `commission * quantity / whole`; when the holders close the whole, the last takes what is left of the commission,
//! so their parts add back to it. **The same part moves the mount's SHARE**: it folds into
//! the mount's ledger row (`MountAttribution`) as a fill of the mount's own order does, so the share the published
//! `MountView.position` reads is flat where the forced close left the account flat. A mount WAITING for its slot after
//! a restart (`CoreCold::pending_owners`, its share a running strategy's) is a holder too, after the live ones, by id
//! text: its part folds into its waiting share (`CoreThread::share_waiting_fold`) and into the closed trades waiting
//! under its id (`CoreCold::pending_closed`, up to the lots they hold), which its mount takes at its bind.
//!
//! **Not booked: an operator's ticket and a reconcile's synthesized fill.** Neither is the strategy's trade or a forced
//! close of it: a ticket is the operator's own order (it lands in the residual row, decision 0116), and a reconcile fill
//! states what the venue did while the core was not listening, which the backtest of the strategy never saw. A mount's
//! ledger records the trades its own strategy and the market's forced closes made, as a backtest's does.
//!
//! # The bar index
//!
//! The simulator's rule, the index of the bar the fill falls in, over the mount's own series as the core holds
//! it (`CoreHot::bars` under the mount's `(venue, symbol, interval)`). That series holds CLOSED bars only and
//! a paper fill folds before its bar joins it, so a fill after the last closed bar's close falls in the bar in
//! progress: its index is the series' length, the one that bar takes when it closes ([`bar_of`]). The series
//! is never trimmed (a close appends, a re-close replaces the last bar), but a SEED replaces it whole (the
//! feed's warm-up and the datahub's start history at a start, a venue that seeds again on a resubscribe): a
//! row keeps the index it was booked at, so after a seed of another length its indices no longer count the
//! series the strategy reads, while its times stay right.
//!
//! # A restart
//!
//! **Every closed row is written ONCE to the closed-trade ARCHIVE beside the journal**
//! (`crates/vike-journal/src/closed_archive.rs`'s `TradeClosedArchive`, the journal's own checksummed frames, in its
//! directory): the core only enqueues a row as its booking closes it ([`CoreThread::archive_closed`], one channel
//! send, no disk work on the fold), and the archive's own thread writes and syncs it. **The ledger's STATE rides every
//! `Snapshot`**: `Snapshot.closed_trades` ([`CoreThread::closed_trades_for_snap`]) carries, per live mount, how far the
//! archive holds its rows ON DISK ("archived through #N"), the few rows after that (the ones the thread had not synced
//! yet), its open lots exactly (each lot's entry commission per unit and contract value with it) and its BAR CLOCK
//! (the newest closed bar of its own series, its index, one bar's length; on a trade-count mount, which has no length,
//! the last bar's own width its slot keeps, journal format 39's position 3). So a `Snapshot`'s size does not grow with the
//! trades a mount closed. A clean stop CLOSES the archive (`TradeClosedArchive::close`: its thread writes what is queued
//! and is joined) before its exit `Snapshot`, so that `Snapshot` carries no row unless a write failed. No time bound:
//! the core's drop joins that thread anyway, and a bound let the exit `Snapshot` race the thread's last `sync_data` on a
//! loaded disk (its rows then rode the `Snapshot` and the next boot wrote them to the archive again).
//!
//! A restart reads the archive ONCE (`crate::replay`'s boot restore: a torn or duplicate frame dropped by its check
//! and its number), puts its rows `0..N` in front of the `Snapshot`'s own, and hands the list on (`CoreConfig::closed_trades`).
//! The fills after the `Snapshot` are journaled already, as the events the engine folds, so the boot restore hands their
//! list on too (`vike_journal::fold::TradeClosedTail`, onto `CoreConfig::closed_tail`, only when the refold folded that tail into
//! the engines), and the core resumes each ledger (`TradeClosedLedger::resumed`) and books every fill and liquidation
//! of the tail on it through the same call, before any mount comes up ([`CoreThread::book_closed_tail`]); the mount
//! then hands the archive again every row from `N` on, whose LAST copy is the one a later read keeps. A fill the
//! engine folded cannot be missing from its mount's ledger: there is no second record to lose, and a row the archive
//! lost to a crash mid-append is in the `Snapshot` or rebuilt from the tail. A tail fill's bar index comes from its own time, counted from the bar
//! clock over the periods the mount's market traded in ([`clock_bar`], the `vike_catalog::trading_calendar` of its kept row): a
//! closed session inside the tail (a crash's tail; a clean stop writes a `Snapshot` and leaves none) counts no bar, as
//! the series the venue stores holds none. A holiday the calendar does not know, or a bar the venue lost, still
//! counts one. On a trade-count mount a tail fill at or after the clock's bar's close is in the one bar that opened
//! since (no count bar of the tail is known), and the slot takes the width back.
//!
//! **A tail fill books what the ACCOUNT booked for it, as of the moment the account folded it.** The refold's replay
//! core folds the tail in journal order, its rate admissions included, so its account books each fill at the rate in
//! force then, while the core that boots holds the rate the tail ENDED on. So the replay core states, in memory, the
//! pair the fill lane reads (`AppliedFill::fx`) for each fill it folds on an account that holds a foreign-quoted symbol
//! ([`CoreThread::record_tail_fill`], onto `CoreCold::closed_tail_recorder`), the boot restore puts it on that fill's
//! tail entry (`vike_journal::fold::closed_tail_booked`), and the ledger books that value and that commission: no
//! second read of the account, no second formula. A fill of a single-currency account carries none and books its own
//! terms, as it did live. **A venue LIQUIDATION of the tail books what the account booked for it too**: the replay
//! core states the account's own answer for the event (`vike_execution::execution_engine::AppliedLiquidation`, the
//! one the live booking takes) as it books it ([`CoreThread::record_tail_liquidation`]), and the ledgers close the
//! quantity it closed, at the commission it charged and the value it folded it with; an event it closed nothing for
//! books nothing. Only a core with a mount reads a liquidation, so one a mount-less replay core folded carries none
//! and books as this core's account reads the frame, at the rate the tail ended on.
//!
//! A mount the `Snapshot` holds no ledger for (a journal written before the key, or a mount mounted after the `Snapshot`)
//! holds what its restored ledger (`MountAttribution`: the ownership file's, else the journal's) says it holds: one
//! lot per open row, at the row's average price, opened when the mount came up, with no commission (it was charged before the
//! restart). Without it, a close after the restart would open the opposite side and book the next entry as its close.
//! The next `Snapshot` carries those lots.
//!
//! **No format step**: a build from before the key ignores it and restores the position as one lot.
//!
//! **Every closed row is kept**, for the mount's life, because `OrderBroker::closed_trades` is the whole list, as a
//! backtest's is, and a shortened list read as complete would be a wrong answer: in memory, and in the archive,
//! which grows by one frame of about 250 bytes per close (`crates/vike-journal/src/record_tests.rs`'s
//! `a_closed_row_is_about_250_bytes`) plus a copy per row a restart writes again, and is never compacted. An archive
//! that cannot be opened or written is an ERROR, and its rows then ride every `Snapshot` as they did before it.
//!
//! # The cost
//!
//! Per delivered fill: one `apply`, a binary search of the mount's bars, and a length compare (the archive); per row it
//! closes, one copy of the row and one channel send. Per strategy dispatch: one `Option<Arc>` copy (`None` until the
//! mount's first fill, a refcount bump after), nothing per tick beyond that and no allocation per message. The ledger
//! grows by a row (and the row's excursion terms) per close for the mount's life, as a backtest's does for its run, and
//! by nothing else: the core marks no bar on a ledger, so it makes each one without marks
//! (`TradeClosedLedger::without_marks`) and no closed row waits for a bar's mark. A `Snapshot` writes only its unsynced
//! rows and lots (snapshot cadence, never the fold); an unmounted slot drops it. Per venue event on a core with a
//! mount: one discriminant test, for the liquidation.
