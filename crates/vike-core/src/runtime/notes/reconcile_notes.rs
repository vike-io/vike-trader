//! The reconcile family's runtime notes (`typed_runtime_notes_spec.md`'s family C): what a reconcile pass, an operator
//! confirm and the POSITION WITHOUT STOP net say in the recent-events ring, each by catalog id and typed params. The
//! core writes the id's word as the ring line and the note as its twin (`journaling/ring.rs`'s `say_recon`), and renders no
//! words: a screen puts them back from the catalog (`vike_tradehub_client::wire::CoreSnapshotWire::recent_said`), and
//! each template is the sentence the line carried before, byte for byte (`crates/vike-core/src/runtime/tests/notes/recon_notes.rs`
//! renders every variant back).
//!
//! An optional clause is its own id, one meaning with several reasons nests the reason, and a sentence of more than
//! `vike_errors::MAX_PARAMS` holes nests a run of them (`crates/vike-errors/src/error_enum.rs`'s "A sentence of more
//! than MAX_PARAMS holes nests a sub-note"). A held row's `detail` stays a text: its producer (`vike_execution::recon`)
//! writes it in words, and the observe wire carries the same words as `ReconcileAlertView::detail`.

use super::*;
use vike_errors::{List, TrimmedFloat};
use vike_marketdata::Symbol;
use vike_model::events::PositionSide;
use vike_model::{Asset, ReconcileDivergenceKind, Venue};

vike_errors::error_enum! {
    /// **What a reconcile pass, an operator confirm and the POSITION WITHOUT STOP net say** in the recent-events ring
    /// (the module doc). Each template is the line's old sentence; `[account …]` is part of it.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreRecon with ids NoteCoreReconId {
        /// A pass that names no account, on a venue this process runs several accounts of: nothing folded.
        PassRefusedNoAccount { venue: Venue, accounts: usize } => "core.recon.pass.refused_no_account":
            "RECON refused: pass for venue {venue} names no account, and this process runs {accounts} accounts of \
             it (nothing folded)",
        /// A pass whose account runs no engine here: nothing folded.
        PassSkippedNoEngine { venue: Venue, account: AccountRef } => "core.recon.pass.skipped_no_engine":
            "RECON skipped: no engine for venue {venue} (account {account})",
        /// The pass booked fills of our own orders (`book_own_fills_filled_while_down`), every id listed.
        BookedOwnFills {
            fills: usize,
            while_down: usize,
            while_up: usize,
            seam: usize,
            account: AccountRef,
            orders: List,
        } => "core.recon.booked_own_fills":
            "RECON booked {fills} fill(s) of our own order(s): {while_down} filled while the node was down, stamped \
             between the restored journal's last record and the start of the account's venue link (else the boot), \
             {while_up} missed while it was up and {seam} of an order the restored state held resting whose trade id \
             its ledger lacked (the shutdown seam, any stamp), these two kinds seen on two passes in a row [account \
             {account}]: {orders}",
        /// [`Self::BookedOwnFills`] that lists the first ids and counts the `more` it left out.
        BookedOwnFillsMore {
            fills: usize,
            while_down: usize,
            while_up: usize,
            seam: usize,
            account: AccountRef,
            orders: List,
            more: usize,
        } => "core.recon.booked_own_fills_more":
            "RECON booked {fills} fill(s) of our own order(s): {while_down} filled while the node was down, stamped \
             between the restored journal's last record and the start of the account's venue link (else the boot), \
             {while_up} missed while it was up and {seam} of an order the restored state held resting whose trade id \
             its ledger lacked (the shutdown seam, any stamp), these two kinds seen on two passes in a row [account \
             {account}]: {orders} ({more} more)",
        /// The FIRST SYNC adopted the venue's figure (`reconcile_balance` on).
        BalanceAdopted { venue: Venue, balance: f64, account: AccountRef } => "core.recon.balance.adopted":
            "RECON balance {venue}: adopted authoritative {balance} [account {account}]",
        /// The legacy path seeded the venue's figure (`reconcile_balance` off): every pass that reports one.
        BalanceSeeded { venue: Venue, balance: f64, account: AccountRef } => "core.recon.balance.seeded":
            "RECON balance {venue}: seeded authoritative {balance} [account {account}]",
        /// A crossing a folding policy took.
        BalanceAbsorbed {
            venue: Venue,
            asset: Asset,
            unexplained: f64,
            venue_balance: f64,
            expected: f64,
            account: AccountRef,
        } => "core.recon.balance.absorbed":
            "RECON balance {venue} {asset}: absorbed {unexplained:+} unexplained (venue {venue_balance} vs expected \
             {expected}) [account {account}]",
        /// A crossing the pass adopted as a deposit (`adopt_a_pure_balance_increase`).
        BalanceAbsorbedDeposit {
            venue: Venue,
            asset: Asset,
            unexplained: f64,
            venue_balance: f64,
            expected: f64,
            account: AccountRef,
        } => "core.recon.balance.absorbed_deposit":
            "RECON balance {venue} {asset}: absorbed {unexplained:+} unexplained (venue {venue_balance} vs expected \
             {expected}) — adopted as a deposit: same figure on two passes, flat book, nothing else held for this \
             account [account {account}]",
        /// A crossing the pass took for the cash the book left out (`adopt_cash_the_book_left_out`).
        BalanceAbsorbedLeftOut {
            venue: Venue,
            asset: Asset,
            unexplained: f64,
            venue_balance: f64,
            expected: f64,
            account: AccountRef,
        } => "core.recon.balance.absorbed_left_out":
            "RECON balance {venue} {asset}: absorbed {unexplained:+} unexplained (venue {venue_balance} vs expected \
             {expected}) — taken: holds a fill or a liquidation this book did not fold, nothing else held for this \
             account [account {account}]",
        /// A new held row, under its confirm id (`file_held_alert`).
        AlertHeld { id: u64, kind: ReconcileDivergenceKind, detail: String, account: AccountRef }
            => "core.recon.alert.held":
            "RECON alert #{id} {kind}: {detail} (awaiting confirm) [account {account}]",
        /// A held row whose words changed.
        AlertRefreshed { id: u64, kind: ReconcileDivergenceKind, account: AccountRef } => "core.recon.alert.refreshed":
            "RECON alert #{id} {kind} refreshed (awaiting confirm) [account {account}]",
        /// A venue's "nothing to reduce" whose position the book no longer holds: nothing held.
        NothingToReduce { venue: Venue, symbol: Symbol, order: OrderClientId, account: AccountRef }
            => "core.recon.nothing_to_reduce.no_position":
            "RECON nothing-to-reduce on {venue} {symbol} (order client id {order}): the book holds no position that \
             close could reduce, so nothing is held [account {account}]",
        /// A held row the account's latest pass covered and did not raise.
        ClearedNotRaised { id: u64, kind: ReconcileDivergenceKind, account: AccountRef }
            => "core.recon.cleared.not_raised":
            "RECON cleared #{id} {kind}: the latest pass no longer raises it [account {account}]",
        /// A held `MissingFill` whose very fill the book has folded.
        ClearedFillFolded { id: u64, account: AccountRef } => "core.recon.cleared.fill_folded":
            "RECON cleared #{id} MissingFill: the book has folded this very fill (same venue, symbol, order and \
             trade) [account {account}]",
        /// A confirm of an id no row holds.
        ConfirmUnknownId { id: u64 } => "core.recon.confirm.unknown_id": "RECON confirm: unknown alert id {id}",
        /// A confirm the account's latest pass contradicts: nothing folded.
        ConfirmRefusedStale { id: u64, kind: ReconcileDivergenceKind, account: AccountRef }
            => "core.recon.confirm.refused_stale":
            "RECON confirm #{id}: REFUSED, the latest pass no longer raises {kind} (nothing folded) [account \
             {account}]",
        /// A confirm of a row whose venue row is unpriced and not flat: nothing booked.
        ConfirmRefusedUnpriced { id: u64, kind: ReconcileDivergenceKind, detail: String, account: AccountRef }
            => "core.recon.confirm.refused_unpriced":
            "RECON confirm #{id} {kind} REFUSED, nothing booked (the detail says what to fix at the venue): {detail} \
             [account {account}]",
        /// A confirm whose row's account runs no engine: the approved events dropped.
        ConfirmNoEngine { id: u64, venue: Venue, account: AccountRef } => "core.recon.confirm.no_engine":
            "RECON confirm #{id}: no engine for venue {venue} (account {account}) (approved events dropped)",
        /// A confirm refused for `why`: nothing booked.
        ConfirmRefused { id: u64, kind: ReconcileDivergenceKind, why: NoteCoreReconWhy, account: AccountRef }
            => "core.recon.confirm.refused":
            "RECON confirm #{id} {kind} REFUSED: {why} [account {account}]",
        /// A confirm that folded what its row proposed.
        ConfirmApplied { id: u64, kind: ReconcileDivergenceKind, detail: String, account: AccountRef }
            => "core.recon.confirm.applied":
            "RECON confirmed #{id} {kind}: {detail} [account {account}]",
        /// [`Self::ConfirmApplied`], and what its fold did beside (`outcome`).
        ConfirmAppliedWith {
            id: u64,
            kind: ReconcileDivergenceKind,
            detail: String,
            outcome: NoteCoreReconOutcome,
            account: AccountRef,
        } => "core.recon.confirm.applied_with":
            "RECON confirmed #{id} {kind}: {detail} ({outcome}) [account {account}]",
        /// [`Self::ConfirmApplied`] that re-registered lost orders.
        ConfirmAppliedReregistered {
            id: u64,
            kind: ReconcileDivergenceKind,
            detail: String,
            reregistered: usize,
            account: AccountRef,
        } => "core.recon.confirm.applied_reregistered":
            "RECON confirmed #{id} {kind}: {detail} (re-registered {reregistered} lost order(s)) [account {account}]",
        /// [`Self::ConfirmAppliedReregistered`], and what its fold did beside (`outcome`).
        ConfirmAppliedReregisteredWith {
            id: u64,
            kind: ReconcileDivergenceKind,
            detail: String,
            reregistered: usize,
            outcome: NoteCoreReconOutcome,
            account: AccountRef,
        } => "core.recon.confirm.applied_reregistered_with":
            "RECON confirmed #{id} {kind}: {detail} (re-registered {reregistered} lost order(s)) ({outcome}) [account \
             {account}]",
        /// A position confirm superseded the held missed fills its figure already holds (`supersede_missed_fills`).
        ConfirmSupersededMissedFills {
            id: u64,
            rows: usize,
            symbol: Symbol,
            side: PositionSide,
            row_ids: List,
            account: AccountRef,
        } => "core.recon.confirm.superseded_missed_fills":
            "RECON confirm #{id} superseded {rows} held MissingFill row(s) of {symbol} {side} ({row_ids}): the venue's \
             figure it booked already holds their fills, so none books again [account {account}]",
        /// Positions bare on a second pass, on a venue that can rest a reduce-only stop (`reconcile_stops.rs`).
        StopCoverMissing { account: AccountRef, venue: Venue, bare: NoteCoreReconBare, book: String, symbol: Symbol }
            => "core.recon.stop_cover.missing":
            "POSITION WITHOUT STOP: {account} {venue}: {bare}. The order report of this venue may not list resting \
             stops (known: bybit); check the venue before placing another stop. If it has none, place a reduce-only \
             stop there, or close the position with `vike-trader trade position flatten {book} {symbol} --node \
             <host:port>`.",
        /// [`Self::StopCoverMissing`] on a venue whose capability row declares no reduce-only stop.
        StopCoverMissingNoRest {
            account: AccountRef,
            venue: Venue,
            bare: NoteCoreReconBare,
            book: String,
            symbol: Symbol,
        } => "core.recon.stop_cover.missing_no_rest":
            "POSITION WITHOUT STOP: {account} {venue}: {bare}. The order report of this venue may not list resting \
             stops (known: bybit); check the venue before placing another stop. This venue's capability row declares \
             no reduce-only stop (no reduce-only flag or no stop kind), so this node does not count on one resting at \
             the venue for this position: a stop the venue itself lists in its order report would count (none was \
             listed), and a stop held by this node (a strategy's, or your `submit --type stop --reduce-only` where the \
             venue has no native stop) counts while the node is up and protects nothing while it is down. A venue \
             that rests its stops per trade may hold one the report did not list, so check the venue. Close the \
             position with `vike-trader trade position flatten {book} {symbol} --node <host:port>` if it needs \
             protection.",
        /// The hourly restate of positions still bare, on a venue that can rest a reduce-only stop.
        StopCoverStill { account: AccountRef, venue: Venue, bare: NoteCoreReconBare, book: String, symbol: Symbol }
            => "core.recon.stop_cover.still":
            "POSITION WITHOUT STOP still: {account} {venue}: {bare}. The order report of this venue may not list \
             resting stops (known: bybit); check the venue before placing another stop. If it has none, place a \
             reduce-only stop there, or close the position with `vike-trader trade position flatten {book} {symbol} \
             --node <host:port>`.",
        /// [`Self::StopCoverStill`] on a venue whose capability row declares no reduce-only stop.
        StopCoverStillNoRest {
            account: AccountRef,
            venue: Venue,
            bare: NoteCoreReconBare,
            book: String,
            symbol: Symbol,
        } => "core.recon.stop_cover.still_no_rest":
            "POSITION WITHOUT STOP still: {account} {venue}: {bare}. The order report of this venue may not list \
             resting stops (known: bybit); check the venue before placing another stop. This venue's capability row \
             declares no reduce-only stop (no reduce-only flag or no stop kind), so this node does not count on one \
             resting at the venue for this position: a stop the venue itself lists in its order report would count \
             (none was listed), and a stop held by this node (a strategy's, or your `submit --type stop \
             --reduce-only` where the venue has no native stop) counts while the node is up and protects nothing \
             while it is down. A venue that rests its stops per trade may hold one the report did not list, so check \
             the venue. Close the position with `vike-trader trade position flatten {book} {symbol} --node \
             <host:port>` if it needs protection.",
        /// The one position said bare is covered or gone.
        StopCoverClearedOne { account: AccountRef, venue: Venue, symbol: Symbol }
            => "core.recon.stop_cover.cleared_one":
            "POSITION WITHOUT STOP cleared: {account} {venue}: 1 position now covered by a stop or no longer open: \
             {symbol}",
        /// Two or three positions said bare are covered or gone, every one named.
        StopCoverCleared { account: AccountRef, venue: Venue, count: usize, symbols: List }
            => "core.recon.stop_cover.cleared":
            "POSITION WITHOUT STOP cleared: {account} {venue}: {count} positions now covered by a stop or no longer \
             open: {symbols}",
        /// More positions said bare are covered or gone: the first named, the `more` counted.
        StopCoverClearedMore { account: AccountRef, venue: Venue, count: usize, symbols: List, more: usize }
            => "core.recon.stop_cover.cleared_more":
            "POSITION WITHOUT STOP cleared: {account} {venue}: {count} positions now covered by a stop or no longer \
             open: {symbols} and {more} more",
        /// A released bracket stop ended unfilled after its entry filled, and no other stop covers the position.
        StopCoverBracketStopDied {
            exit: OrderClientId,
            entry: OrderClientId,
            account: AccountRef,
            venue: Venue,
            gap: NoteCoreReconGap,
            book: String,
            symbol: Symbol,
        } => "core.recon.stop_cover.bracket_stop_died":
            "POSITION WITHOUT STOP: the stop {exit} of bracket entry {entry} ended unfilled after the entry filled: \
             {account} {venue}: {gap} has no full stop. Place a reduce-only stop there, or close the position with \
             `vike-trader trade position flatten {book} {symbol} --node <host:port>`. This node does not flatten it.",
    }
}

vike_errors::error_enum! {
    /// **Why an operator's confirm booked nothing** ([`NoteCoreRecon::ConfirmRefused`]'s `why`): the clause after its
    /// `REFUSED:`, which the confirm's log line carries too (`reconcile_pass.rs`'s `log_confirm`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreReconWhy with ids NoteCoreReconWhyId {
        /// The local position moved since the pass (`ReconcileHeldAlert::resize_from`).
        ResizeMoved { symbol: Symbol, side: PositionSide, now: f64, saw: f64 } => "core.recon.why.resize_moved":
            "the local {symbol} {side} is now {now} where the pass saw {saw}: nothing booked; the next pass raises \
             the row again against the book as it is",
        /// The fold would drop a proposed fill (`vike_execution::Engine::fill_drop_reason`).
        FillWouldDrop { symbol: Symbol, reason: vike_execution::FillDrop } => "core.recon.why.fill_would_drop":
            "the engine would drop the fill on {symbol}: {reason}. Nothing booked; the next pass raises the row again",
        /// A missed fill the confirm of `by` superseded (`supersede_missed_fills`).
        Superseded { by: u64 } => "core.recon.why.superseded":
            "superseded by the confirm of #{by}: the venue's figure it booked already holds this fill, so nothing is \
             booked",
    }
}

vike_errors::error_enum! {
    /// **What a confirm's fold did beside what its row proposed** ([`NoteCoreRecon::ConfirmAppliedWith`]'s
    /// `outcome`): a fill the fold dropped, or an orphan position dropped, shrunk or not
    /// (`reconcile_pass.rs`'s `drop_orphan_position`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreReconOutcome with ids NoteCoreReconOutcomeId {
        /// The fold dropped `dropped` of the `fills` proposed fills.
        PartlyBooked { dropped: usize, fills: usize } => "core.recon.outcome.partly_booked":
            "NOT booked whole: the engine dropped {dropped} of {fills} proposed fill(s)",
        /// The orphan position was flat already.
        AlreadyFlat => "core.recon.outcome.already_flat": "the local position is already flat: nothing booked",
        /// The orphan position was dropped at its own average price.
        Dropped { symbol: Symbol, side: PositionSide, qty: f64, average_price: f64 } => "core.recon.outcome.dropped":
            "dropped the local {symbol} {side} {qty} at its own average price {average_price}: zero PnL, no commission",
        /// A spot wallet holding less: the position shrank to the wallet's figure.
        Shrank { symbol: Symbol, side: PositionSide, from: f64, to: f64, average_price: f64 }
            => "core.recon.outcome.shrank":
            "shrank the local {symbol} {side} from {from} to the wallet's {to} at its own average price \
             {average_price}: zero PnL, no commission",
        /// The orphan position was NOT dropped, for `refusal`.
        DropRefused { refusal: super::refusals::RefusalCoreOrphanDrop } => "core.recon.outcome.drop_refused":
            "{refusal}",
    }
}

vike_errors::error_enum! {
    /// **The positions a POSITION WITHOUT STOP line names** ([`NoteCoreRecon::StopCoverMissing`]'s `bare`): how many,
    /// and the first three, `; ` between them, each a [`NoteCoreReconGap`].
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreReconBare with ids NoteCoreReconBareId {
        /// One position.
        One { a: NoteCoreReconGap } => "core.recon.bare.one": "1 position with no full stop: {a}",
        /// Two positions.
        Two { a: NoteCoreReconGap, b: NoteCoreReconGap } => "core.recon.bare.two":
            "2 positions with no full stop: {a}; {b}",
        /// Three positions.
        Three { a: NoteCoreReconGap, b: NoteCoreReconGap, c: NoteCoreReconGap } => "core.recon.bare.three":
            "3 positions with no full stop: {a}; {b}; {c}",
        /// `count` positions: the first three named, the `more` counted.
        More { count: usize, a: NoteCoreReconGap, b: NoteCoreReconGap, c: NoteCoreReconGap, more: usize }
            => "core.recon.bare.more":
            "{count} positions with no full stop: {a}; {b}; {c} and {more} more",
    }
}

vike_errors::error_enum! {
    /// **One position short of a stop**: its symbol, which way it is held and its size, each size written as a person
    /// writes it (ten places at most, no trailing zeros), and how much of it a stop covers.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteCoreReconGap with ids NoteCoreReconGapId {
        /// No stop covers any of it.
        Bare { symbol: Symbol, held: NoteCoreReconHeld, size: TrimmedFloat } => "core.recon.gap.bare":
            "{symbol} {held} {size:#.10}",
        /// A stop covers `covered` of it, and `left` has none.
        Partly {
            symbol: Symbol,
            held: NoteCoreReconHeld,
            size: TrimmedFloat,
            covered: TrimmedFloat,
            left: TrimmedFloat,
        } => "core.recon.gap.partly":
            "{symbol} {held} {size:#.10} (a stop covers {covered:#.10}, {left:#.10} has none)",
        /// A dead bracket stop's position, of which another stop covers `covered`.
        BracketPartly { symbol: Symbol, held: NoteCoreReconHeld, size: TrimmedFloat, covered: TrimmedFloat }
            => "core.recon.gap.bracket_partly":
            "{symbol} {held} {size:#.10} ({covered:#.10} of it is covered by another stop)",
    }
}

vike_errors::error_enum! {
    /// Which way a position short of a stop is held ([`NoteCoreReconGap`]'s `held`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NoteCoreReconHeld with ids NoteCoreReconHeldId {
        /// Held long.
        Long => "core.recon.held.long": "long",
        /// Held short.
        Short => "core.recon.held.short": "short",
    }
}

impl NoteCoreReconHeld {
    /// The way a position of direction `dir` is held: long above zero, short otherwise.
    pub(crate) fn of_direction(dir: i32) -> Self {
        if dir > 0 { Self::Long } else { Self::Short }
    }
}
