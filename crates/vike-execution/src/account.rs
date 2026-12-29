//! FillEvent-derived account read-model: positions + realized PnL from the fill stream.
//!
//! - per-venue: `apply_fill` refuses a fill whose `venue` is not `self.venue` ([`FillFold::ForeignVenue`]).
//! - per-symbol contract value (kind plus per-unit factor): `contract_value_of(symbol)` with the legacy scalar default as a linear unit.
//! - explicit `balance_mode` (Delta | Authoritative); `equity_all(seed)` is mode-aware;
//!   `apply_account_state` flips the mode after each authoritative balance assignment.
//! - `fold` is the SOLE writer of position + realized PnL (called by both `apply_fill` and
//!   `apply_liquidation` — one compute_fill block, no drift).
//! - `apply_fill` is IDEMPOTENT PER `trade_id` (see "Fill dedup" below).
//! - NO equity cache anywhere (catastrophic-cancellation risk) — every read is a sparse
//!   full recompute.
//! - Maps are `IndexMap` so f64 summation order in `equity_all` is FIXED. **NEVER a HashMap** —
//!   the insertion order IS the f64 fold order the parity gate pins, bit-for-bit, against the
//!   frozen `fixtures/r0/account_scenarios.json` bytes, which are the oracle themselves.
//!
//! ## Fill dedup: the check lives ON the aggregate that owns the money
//!
//! [`Account::apply_fill`] moves money (`balance -= commission`, `commissions_paid +=`, the position
//! fold, `realized_pnl +=`), and several producers re-deliver an already-folded fill BY DESIGN:
//! the `exec_actor::run_loop` gap sentinel's resync, the `user_data::run_user_resync`
//! replay, hyperliquid's `userFills` `isSnapshot` frame (re-sent on EVERY reconnect), and the
//! venue twins listed on [`Account::duplicate_fills_refused`]. So [`Account`] owns the ledger,
//! [`Account::apply_fill`] consults it before anything moves and reports the outcome as a
//! [`FillFold`]: a caller that ignores the return still cannot double-count.
//! `Engine`'s `seen_trade_ids()`, `local_view()`, `EngineSnapshot` wire and
//! `seed_seen_trade_ids` all read/write THIS set — one authority.
//!
//! **The key choice: the bare `trade_id`, its narrowness DETECTED rather than assumed away.**
//! A fully qualified key would be `(AccountId, InstrumentId, TradeId)`. The account component is redundant here
//! (an `Account` IS per-venue-per-account), the instrument one is NOT: binance/aster `t` and okx
//! `tradeId` are per-SYMBOL venue sequences, so on a multi-symbol engine
//! (`Engine::extra_symbols`, which combo lowering populates) two executions can share an
//! id string; `vike_execution::testing::TestExecutionClient`'s `simt{n}` is a per-CLIENT counter
//! (`vike_paper` names its fills by their order client id, `paper-<order client id>-<n>`, so its books
//! and a restarted process never repeat one). The key stays bare because WIDENING it loses money: the reconcile lane compares
//! venue ids against this set as BARE STRINGS (`vike_execution::recon::diff`'s
//! `local.seen_trade_ids.contains(f.trade_id.as_str())`), and a `FillReport`'s symbol is the
//! venue's spelling, not necessarily the unified one, so with a composite key `diff` would call an
//! already-folded fill a `MissingFill` and `resolve` would fold it a SECOND time. Widening also
//! changes what `EngineSnapshot::seen_trade_ids` writes (each id's text), moving the journal `state_hash`
//! fence, which is the deferred schema-versioning question (`docs/decisions/`).
//!
//! **The fingerprint collision detector.** Beside each id the ledger stores an FNV-1a64 over
//! `(symbol, side, last_qty, last_price)` (`fill_print`). Same id AND same fingerprint is a
//! re-delivery: refused, counted into [`Account::duplicate_fills_refused`], silent. Same id and a
//! DIFFERENT fingerprint is an id COLLISION, a genuine fill about to be dropped: counted into
//! [`Account::colliding_fills_refused`] and logged at ERROR naming both fills. It is still
//! refused: folding on a mismatch would make the guard depend on venue price/qty rounding being
//! stable, and a re-delivery whose px re-encoded in the last ulp would double count. The key errs
//! toward DROPPING a genuine fill; the fingerprint makes that drop visible so an operator can
//! reconcile. A restored entry ([`Account::seed_seen_fill_ids`]) carries [`PRINT_UNKNOWN`] and is
//! never reported as a collision: a prior session's fingerprints are not on the journal wire.
//!
//! An EMPTY `trade_id` is unrepresentable (`FillEvent::trade_id` is a `TradeId`, whose
//! constructor refuses the empty string), so no fill escapes the guard.
//!
//! **Why the set is UNBOUNDED in the process, and a WINDOW in the journal.** It grows tens of bytes
//! per distinct fill for the process lifetime (a restart starts it again from the `Snapshot`'s
//! window). Every COUNT cap (Hummingbot's 2000, an LRU) re-admits
//! a duplicate the moment a replay window reaches back further than the cap, and the widest window
//! here is not a fill count: `config.reconcile_lookback_ms` is one hour by default and up to 49.7
//! days, and some venue history endpoints are row-count-bounded with no start time. Nor is a flat
//! position a place to forget: a fill re-delivered after the flat would open a phantom position. So
//! the process keeps every id, and only the journal `Snapshot` (rewritten whole at its cadence) keeps
//! a TIME window of them, sized to the node's reconcile read-back, with a floor that refuses what the
//! window cannot judge: `fill_window`'s module doc. See `crates/vike-execution/CLAUDE.md`.
//!
//! ## Key types: typed, not owned
//!
//! A position is keyed by [`PositionKey`], an [`InstrumentKey`] and its [`PositionSide`], and the mark slot by the
//! [`InstrumentKey`] alone: the account's own [`Venue`] and the event's ALREADY interned [`Symbol`], so building a key
//! in `apply_fill`, `apply_liquidation`, the mark slot and every `mark_of`/`unrealized_of_key` read allocates nothing and
//! reads no text. An inbound event names its venue typed (`vike_model::Venue`), so the account compares it with its own
//! (one byte) and then keys by it: no event's venue is parsed on the fold. Interning soundness: symbol is bounded by the instruments a session touches
//! (`vike_model::events`' module doc is the authority); a caller holding TEXT builds a key once at its door
//! (`InstrumentKey::new`).
//!
//! WIRE IS UNCHANGED: the key is in memory only (no serde); [`crate::engine_snapshot::EngineSnapshotAccount`] writes
//! its own flat tuples, the venue's word and the symbol's text, and `PositionSide` serializes to
//! `"BOTH"/"LONG"/"SHORT"` (`rename_all = "UPPERCASE"`), so the DTO and the `state_hash` fence over its canonical JSON
//! are byte-identical to `String` keys (pinned by
//! `engine_snapshot::tests::account_snapshot_key_wire_is_byte_identical`).
//!
//! The side is the closed-set [`PositionSide`]: every producer (the fill lane and
//! `ReconcileSnapshot::position_sides`) already carries the enum, so no string reaches a key.
//!
//! ## What a venue figure paid for, and its named residuals
//!
//! An `Authoritative` equity adds back what the venue's cash figure paid for ([`Account::paid_at_balance_sync`]).
//! Each figure is anchored on what it holds of the fills folded so far (`Account::recent_fills`): a wallet frame the
//! venue stamps (`vike_venues::balance_figure_stamped_by_venue`) by the fills' stamps, and a figure our clock stamps (a
//! reconcile pass's balance read, a frame a pass proposes on a venue without stamped frames) by when each fill reached
//! the core. ⚠ **Where the law cannot tell, it never overstates**: a fill that reached the core after a pass began its
//! balance read may or may not be in that figure, and it is counted the way that reads the LOWER equity (a buy out of
//! it, a sale in it); a dropped row it would need, or a figure whose meaning is unproven, falls back to the figure
//! alone, as before the cost was counted. Its limits, known and kept:
//!
//! - **Clock skew.** A pass's figure and the `BalanceDrift` frame it proposes are stamped by the pass's balance read on
//!   THIS process's clock, and a fill that lands after the pass folded is ordered by the venue's stamp against it: one
//!   stamped before the read the lower way (`Account::figure_by_read`), one stamped after it as out. On binance, aster
//!   and bybit the proposed frame orders the fills before it by their stamps too. A venue clock ahead of ours by more
//!   than the gap between such a fill and the read reads a sale it made before the read as after it, its proceeds once
//!   more until the next figure.
//! - **A venue's REST cash read lagging its matching** reads a fill that reached the core before the read as paid when
//!   the figure does not hold it yet.
//! - **A stamp tie** (binance's `E` equal to `T` at the millisecond, bybit's `creationTime` equal to `execTime`): a
//!   frame landing AFTER the fill it ties holds it; one landing BEFORE it holds it the lower way, a sale held and a buy
//!   not, so a buy whose frame lands first is short by its cost and commission until the next frame (and two diffed passes may
//!   absorb that as a deposit). The stamp alone cannot tell the two; binance's `u` (last account update) could.
//! - **The 64-fill cap** (`RECENT_FILLS_MAX`, a `shortcut:`): a figure that would need a row the cap dropped (an older
//!   frame landing after more than 64 fills, more than 64 fills inside one pass) takes the figure alone at its lower
//!   reading, a long's cost out of it and a short's proceeds in it, until the next figure. With
//!   `flags.reconcile_balance` on, on a venue with no wallet frame (okx, deribit, alpaca, ibkr) that next figure is a pass,
//!   whose diff then holds a false `BalanceDrift` of the longs' cost, which nothing adopts.
//! - **A coin withdrawn or sold by hand** is out of what the figure paid from the first wallet frame that lists its coin
//!   below the book (binance, aster, bybit) or the first pass that reports it so (`Account::paid_shortfall`), and its
//!   gain with it; its loss counts until an operator confirms the held drift. Between the event and that frame or pass
//!   the whole coin counts (a venue with no wallet frame: until its next pass). A fill a frame holds and the book has
//!   not folded yet is told by its stamp, a tie as the cash takes it. A pass's finding holds no later fill: our own
//!   sale it found gone before its fill landed is counted the lower way when it lands
//!   (`Account::keep_unproven_in_figure`). A pass whose position read began before a frame landed shrinks no gap that
//!   frame found (the manager reads positions before the balance), nor one whose moments are unknown (a pass that names
//!   no start): that gap waits for the next frame of the coin or a pass that began after it. A pass whose report says
//!   the venue holds NONE of a long (no row, an empty report included: deribit sends none for an option no longer held;
//!   or a flat row: alpaca and ibkr make one up for a listed option) counts what is gone at nothing, its loss as well
//!   as its gain, since the cash holds what it became, and `diff` holds the same symbol for the confirm (one premise,
//!   `vike_execution::recon::venue_holds_none`). A restored gap counts the lower way until the next pass reads it again.
//! - **bybit's classic account** (`CONTRACT` and `SPOT` wallets): no wallet frame says which account it is, so a bybit
//!   figure counts no paid holding until a reconcile pass reads the unified wallet (`Account::holdings_unproven`,
//!   `vike_venues::balance_paid_holdings_wait_for_pass`); a classic account has no unified wallet, so its pass's read
//!   is taken to fail (unmeasured) and the figure stays valued as cash alone. On a unified account the pass states a
//!   pledged coin at rate 1, not the venue's tiered collateral ratio (not read): there the margin clock is late by
//!   `(1 − ratio)` of the coin's value.
//! - **A coin no pass has stated a collateral rate for is not pledged** (`Account::collateral_rates`): the margin clock
//!   leaves it out of the cross pool whole (`Account::collateral_excluded_priced`) until the first pass that reads its
//!   row, so for a coin bought since the last pass it can reduce a perpetual sooner than the venue would. Amended
//!   2026-12-28 by the owner's «as you offer»: while the account's start still waits for its first pass (the restart
//!   window, decision 0246), on a venue whose pass states rates (`vike_venues::collateral_rate_stated_by_venue`: okx,
//!   bybit), the clock counts such a coin whole, so the first start after the upgrade reduces nothing on it; the
//!   liquidation badge reads no trading status and leaves it out in that window too. A rate a pass stated, 0 included,
//!   stands until the next pass that reads the row (a failed read is no pass), and a restart keeps it
//!   (`EngineSnapshotAccount::collateral_rates`), so the window covers only a coin no pass has ever stated.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::hash::BuildHasherDefault;
use trade_id_ledger::TradeIdLedger;
use vike_marketdata::{Symbol, WordHash};
use vike_model::events::{FillEvent, PositionSide, TradeId};
use vike_model::{InstrumentKey, MarginMode, Venue};

pub mod fill_window;
mod fold;
pub(crate) mod fx;
mod marks;
mod snapshot;
mod symbol_terms;
pub(crate) mod trade_id_ledger;
mod valuation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BalanceMode {
    Delta,
    Authoritative,
}

/// **THE equity law of a [`BalanceMode::Delta`] ledger**, the one the live core and the simulator both compute, so a
/// backtest and a paper mount of the same book read the same bits (backtest = live): the seed, plus `balance` (what
/// the ledger booked besides its trades: every commission out and every funding in, one running total in event order), plus
/// `realized` (every closed portion's PnL, one running total in fill order), plus `unrealized` (each open position's
/// `vike_model::ContractValue::unrealized_pnl`, summed by `vike_math::summation::compensated_sum` in the book's order:
/// [`Account::positions`]' order, each symbol's first fill first). The additions run left to right as written, and the
/// bits depend on that. [`Account::equity_all`] and `Engine::resolved_equity` read it, and so do the simulator's
/// `OrderBrokerSimulator::equity_now` and its equity log's rebuild.
#[inline]
#[must_use]
pub fn delta_equity(seed: f64, balance: f64, realized: f64, unrealized: f64) -> f64 {
    seed + balance + realized + unrealized
}

/// A position ledger entry: `{"size", "average_price"}`, plus the margin-mode carrier.
///
/// `margin_mode`/`isolated_margin` are `#[serde(skip_serializing_if)]` on their default
/// (`Cross` / `None`), so a cross position serializes to EXACTLY `{"size":…,"average_price":…}` —
/// keeping every snapshot/journal, and the `EngineSnapshotAccount` `state_hash` fence, byte-identical.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
pub struct PositionEntry {
    pub size: f64,
    pub average_price: f64,
    /// Per-position margin mode (`Cross` = whole-account collateral). Carried forward across
    /// fills by `Account::fold`.
    #[serde(default, skip_serializing_if = "MarginMode::is_cross")]
    pub margin_mode: MarginMode,
    /// Allocated isolated-margin wallet (account currency); `None` for cross, meaningful only
    /// under `MarginMode::Isolated`. The core's liq-pool inputs subtract it from the cross pool
    /// (`vike_core::snapshot::build`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolated_margin: Option<f64>,
    /// The lot the pre-trade gate holds the symbol to, as the engine last stated it: stored by the fill fold, which
    /// already read it (`Account::put_position_on_lot`), and where a symbol's lot is stated (`Account::note_lot`:
    /// assembly, admission, restore), never looked up per publish. `None` while the gate holds the symbol to no lot.
    /// The published row carries it (`crate::PositionView::lot`), so a reader beside the gate reads a reduce on it as
    /// the gate does (decision 0346). `serde(skip)`: no journal, snapshot or `state_hash` byte moves.
    #[serde(skip)]
    pub lot: Option<f64>,
}

/// Equal on what the ledger holds and writes: `lot` is the gate's fact, never written and stated again at a restore,
/// so a snapshot equals its journal round trip.
impl PartialEq for PositionEntry {
    fn eq(&self, other: &Self) -> bool {
        let Self { size, average_price, margin_mode, isolated_margin, lot: _ } = *self;
        size == other.size
            && average_price == other.average_price
            && margin_mode == other.margin_mode
            && isolated_margin == other.isolated_margin
    }
}

/// Position key: the instrument and its position side — `Both` for one-way/spot; the side reserves the
/// hedge-mode dimension for perps. Both are `Copy`, so building one allocates nothing (module doc, "Key types").
/// The mark slot keys on the [`InstrumentKey`] alone.
pub type PositionKey = (InstrumentKey, PositionSide);

/// A [`PositionKey`] under a type of its own, hashed and compared as the key itself: the key of
/// [`PositionProbeLookup::probe`], so the map's `get` for it is an instance with that one caller.
#[derive(Hash)]
struct PositionProbe(PositionKey);

impl indexmap::Equivalent<PositionKey> for PositionProbe {
    fn equivalent(&self, key: &PositionKey) -> bool {
        self.0 == *key
    }
}

/// The hashed position probe, implemented for the positions map's own TYPE so that it is laid out where that map's
/// lookup is (the impl's doc has why).
trait PositionProbeLookup {
    /// The entry `key` names in `account`'s positions, by its hash.
    fn probe<'a>(account: &'a Account, key: &PositionProbe) -> Option<&'a PositionEntry>;
}

/// [`Account::position_entry_key`]'s lookup past the scan, every order's reads (the gate's size, the mint's intent, a
/// fill's fold), ONE out-of-line call holding the whole probe, as main's `IndexMap::get` was before #4238 (callgrind,
/// folio-core 10 000 × 100: 84 instr a probe). A body of THIS crate, so the map's instances are this crate's, and not
/// by how a caller's crate splits `IndexMap`'s generic instances among its codegen units: in a core's crate the
/// map's probe went out of line from its `get` (F0 of 2026-12-12: +21 instr a probe, folio-core 100 symbols +240
/// instr a step). rustc puts a method in the codegen unit of its impl's SELF type, so this one shares the unit of the
/// map's `get` for [`PositionProbe`] (an instance with this one caller), which is inlined into it whole. It takes the
/// `Account`, so a caller passes what it passed before. As `Account`'s own method it was a frame around the crate's
/// shared `get_index_of` (94 a probe), or a jump into the `get` for `PositionProbe` (86); taking the map as `self`,
/// its callers' code moved (folio-core 100 symbols idle +23 000 instr a run, in `tell_statuses`). It asks
/// [`Account::position_hot`] first, inside this call, so its callers' inlined reads keep their shape: an order's reads
/// after its first, and a fill's read after its fold, compare one key there and hash nothing.
impl PositionProbeLookup for IndexMap<PositionKey, PositionEntry, BuildHasherDefault<WordHash>> {
    #[inline(never)]
    fn probe<'a>(account: &'a Account, key: &PositionProbe) -> Option<&'a PositionEntry> {
        let positions = &account.positions;
        if let Some((held, entry)) = positions.get_index(account.position_hot.get())
            && *held == key.0
        {
            return Some(entry);
        }
        let (at, _, entry) = positions.get_full(key)?;
        account.position_hot.set(at);
        Some(entry)
    }
}

/// Rows up to which a read of the positions by a symbol's TEXT (`Account::position_entry`) scans them comparing the
/// venue and the text instead of interning the name and hashing (the price board's `LINEAR_SCAN_CELLS` rule): a few
/// compares cost less than an intern. Not a limit. The gate's position (`Engine::gate_position_size_of_key`) reads
/// every side of a symbol in one such scan.
pub(crate) const LINEAR_SCAN_ROWS: usize = 8;

/// `Account::value_handles` of a contract-value grid: each row under its symbol interned (cold, a writer's).
fn value_handles_of(
    values: &IndexMap<String, vike_model::ContractValue>,
) -> IndexMap<Symbol, vike_model::ContractValue, BuildHasherDefault<WordHash>> {
    values.iter().map(|(symbol, value)| (Symbol::new(symbol), *value)).collect()
}

/// The venue an engine snapshot's word names (the DTO writes the word, so its bytes do not move), read once where the
/// snapshot is read (`crate::engine_snapshot`'s `snapshot_venue_word`, for the engine's and its account's venue, and
/// its `position_rows` and `mark_rows`, for a row's). The EMPTY word is the placeholder primary of a core
/// that started with no account (`vike_core::spawn_core_without_accounts`), journaled before the venue was typed: a
/// book with no venue behind it, `Venue::User`, which that placeholder is now.
///
/// # Errors
/// A word that is no venue this build knows, in words that name the known ones.
pub(crate) fn snapshot_venue(word: &str) -> Result<Venue, String> {
    if word.is_empty() {
        return Ok(Venue::User);
    }
    Venue::from_word(word).ok_or_else(|| {
        format!(
            "the snapshot names the venue `{word}`, which this build does not know (one of {})",
            Venue::WORDS.join(", ")
        )
    })
}

/// The next stamp of an account's layout (`Account::values_epoch`): one counter for the process,
/// so a stamp is never reused by another state of any account (`Relaxed`: only uniqueness is asked of it, and a
/// fetch-add gives that).
fn next_stamp() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// WHICH PRICE CONCEPT a write into the account mark slot carries.
///
/// `Account.marks` is a SINGLE UNTAGGED SCALAR per symbol, read by `LiveBroker.price`, the published
/// `CoreSnapshot::marks` and the fallbacks of the trailing-stop seed and `Engine::coin_rate` (when the
/// board has no price). It values no position: equity, PnL, margin and the margin-call and drawdown
/// laws read the side-aware `PriceBoard` resolver (owner, 2026-11-15: a long at the bid, a short at the
/// ask), `AppliedFill::equity_after` and the liquidation-price badge included. Feeds write it
/// at very different cadences, so without a rule a klines lane at one bar/second would stomp a 1s
/// venue mark.
///
/// **THE LAW** (enforced inside [`Account::set_mark_from`] at write, and for an ENGINE's bar closes and ticks, which
/// live in its board cell, at read in closed form by `Account::mark_over`; nowhere else):
/// while a symbol's slot holds a GENUINE VENUE MARK ([`MarkSource::is_venue_mark`]) observed
/// within its source's OWNERSHIP WINDOW, that mark OWNS the slot and a [`MarkSource::BarClose`]
/// or [`MarkSource::TradeTick`] write for that symbol is DROPPED. Otherwise last-write-wins.
/// An engine's account mark is `Engine::account_mark` (decision 0309 as amended 2026-12-02).
///
/// **PER-SOURCE WINDOWS**, keyed off the CURRENT OWNER's source:
/// - [`MarkSource::VenueMark`] — a streamed mark (~1s cadence) — uses `mark_staleness_ms`
///   (default 10s, ~10 missed ticks).
/// - [`MarkSource::ReconcileMark`] — sampled at the RECONCILE cadence (default 60s) — uses the
///   longer `reconcile_staleness_ms` (default 150s), so ownership stays CONTINUOUS across passes
///   instead of expiring and alternating with closes every minute.
///
/// Consequences:
/// - A venue with NO mark stream and NO reconcile mark never has an owned slot: plain
///   last-write-wins.
/// - A mark stream that DIES hands the slot back after its window and closes resume, so
///   valuation degrades to the previous rung instead of freezing at a stale mark.
/// - A venue mark never blocks ANOTHER venue mark, so a reconcile mark replaced by a streamed
///   mark immediately reverts to the short streamed window.
///
/// Nothing is lost to the resolver: the dropped concepts still fill their own `PriceBoard` slots
/// (`set_bar_close` / `set_last_trade`), where the per-source valuation chain lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkSource {
    /// The venue's OWN mark/index price off a dedicated stream (`@markPrice@1s`, bybit
    /// `tickers.markPrice`, okx `mark-price`, HL `activeAssetCtx.markPx`) or off a fill's
    /// `mark_price` field. The concept the perp liquidation/valuation law is defined in terms of.
    VenueMark,
    /// The venue's own mark for a position as REPORTED BY A RECONCILE SNAPSHOT
    /// (`ExecReport::position_mark_price`). Genuinely the venue's mark — just sampled at the
    /// reconcile cadence (default 60s) rather than streamed, so it goes stale between passes and
    /// hands the slot back. Ranked EQUAL to [`Self::VenueMark`]: it is the same number from the
    /// same venue, and for a venue with no mark stream it is the only real mark available.
    ReconcileMark,
    /// The close of a COMPLETED candle. Up to one full bar interval stale by construction, and
    /// on a perp it is the LAST TRADED price, not the index-derived mark the venue liquidates on.
    BarClose,
    /// A sub-bar print: a trade tick, or a quote-derived price on the tick lane. Fresher than a
    /// close, still not the mark.
    TradeTick,
}

impl MarkSource {
    /// Whether this source is a genuine venue mark — the two variants that may OWN the slot.
    pub fn is_venue_mark(self) -> bool {
        matches!(self, MarkSource::VenueMark | MarkSource::ReconcileMark)
    }
}

/// Default ownership window for a STREAMED venue mark: about ten missed ticks of a 1s venue mark
/// stream. Mirrored by `vike_core::CoreConfig::mark_staleness_ms`, which overwrites it on the
/// live path.
pub const DEFAULT_MARK_STALENESS_MS: i64 = 10_000;

/// Default ownership window for a RECONCILE mark ([`MarkSource::ReconcileMark`]): 2.5× the
/// default reconcile interval (`config.reconcile_interval_ms`, 60s), so the slot stays owned
/// CONTINUOUSLY between passes.
///
/// It matters only where a reconcile mark is WRITTEN: `Engine::apply_snapshot`, which no
/// runtime path calls (tests and the frozen `fixtures/r5/` replay only; the live reconcile driver
/// sends `Command::ReconcileReports`, which files none). It is NOT a gate on any reconcile pass: a longer
/// interval skips and delays nothing. Mirrored by
/// `vike_core::CoreConfig::reconcile_mark_staleness_ms`, which overwrites it on the live path.
pub const DEFAULT_RECONCILE_STALENESS_MS: i64 = 150_000;

/// How long a quote-currency conversion rate (`Account::quote_rate_of`) stays usable, in the engine's
/// clock ms: past it the symbols quoted in that currency refuse OPENING orders (`quote-rate-stale`)
/// while a covered reduce still passes and the valuation keeps the last rate. The node refreshes a
/// rate by re-admitting the symbol, about once a minute while a position is held, so two minutes is
/// two missed refreshes. A constant, not a knob: the verdict is part of what a replay reproduces, so
/// making it configurable means putting it where the gate's other limits are journaled. Every live and
/// paper engine judges at it, always: nothing on their path calls [`Account::set_quote_rate_ttl_ms`], and no
/// setting reaches it. Only a history core, which writes no journal, sets another window (two of its
/// conversion pair's intervals, the backtest's own rule).
pub const DEFAULT_QUOTE_RATE_TTL_MS: i64 = 120_000;

/// How far AHEAD of the engine's clock a rate's `rate_as_of_ms` may be and still be believed. The
/// node stamps the rate with the same process clock the engine's `now_ms` comes from, so the
/// honest difference is zero; five seconds absorbs a stamp taken on one thread and folded on
/// another. A stamp beyond it (a µs or ns epoch, `i64::MAX`, a clock that stepped) is refused
/// (`quote-rate-future`) because it would otherwise PIN the rate: every real refresh is older than
/// it, so the newer-wins rule would keep the pinned rate for ever and the age test (`now - as_of`)
/// would never call it stale.
pub const QUOTE_RATE_FUTURE_SKEW_MS: i64 = 5_000;

/// How much LATER than a refused jump the offer that confirms it must be stamped. A jump is
/// accepted only when it is offered a second time (`MAX_QUOTE_RATE_STEP`); two offers with one stamp
/// (a re-delivered command, or two symbols of one currency in one refresh batch) are ONE
/// observation, not two, and never confirm each other.
pub const MIN_QUOTE_RATE_CONFIRM_GAP_MS: i64 = 1_000;

/// What `Account::restore_fx_symbol` did with one symbol of a restored admission list.
pub(crate) enum FxRestore {
    /// The snapshot does not list the symbol as foreign-quoted: restore it as an ordinary one.
    NotForeign,
    /// The symbol is back in the fx book with its currency's rate and its effective value.
    Restored,
    /// The snapshot lists the symbol as foreign-quoted but holds no rate for its currency: it is left
    /// out, so it cannot be folded at its own unit.
    Unusable,
}

/// The largest factor (either way) a currency's rate may move in ONE accepted update. A rate beyond
/// it is refused as `quote-rate-jump` and remembered with its stamp; the SAME rate offered again,
/// stamped at least [`MIN_QUOTE_RATE_CONFIRM_GAP_MS`] later and no older than
/// [`DEFAULT_QUOTE_RATE_TTL_MS`], is accepted as a real move (two observations, not one delivered
/// twice). This is the engine's only defence against a rate in the wrong direction after a good one
/// (USDJPY as `150` after `0.00667` is a 22,500x step); the first rate of a currency has nothing to
/// be compared with, so orientation is the node's rate builder's to get right.
pub const MAX_QUOTE_RATE_STEP: f64 = 1.5;

/// How many reconcile passes may take the venue's figure after a fill or a liquidation this account
/// refused ([`Account::note_unfolded_cash`]). Two, not one: a pass's balance read can leave just
/// before the fill lands at the venue and be folded just after the refusal, so the first pass may
/// show nothing yet and the second is the one that heals.
pub const UNFOLDED_CASH_PASSES: u8 = 2;

/// The fingerprint stored for a ledger entry whose identity is UNKNOWN — a `trade_id` seeded from a
/// durable source ([`Account::seed_seen_fill_ids`]) rather than observed by this session's fold.
/// Compares equal to nothing, so such an entry is refused as a plain duplicate, never reported as
/// a collision (prior-session fingerprints are not on the journal wire).
pub const PRINT_UNKNOWN: u64 = 0;

/// The `(venue, word)` pairs already said ([`long_asset_stated`]): one line each per process.
static LONG_ASSETS_SAID: std::sync::Mutex<Vec<(Venue, vike_model::Asset)>> =
    std::sync::Mutex::new(Vec::new());

/// A ledger took an amount (`what`) in a LONG asset word (`vike_model::Asset::is_long`, a code past the inline seven
/// bytes): said once per `(venue, word)`, with the word. The amount itself is booked exactly as any other (the word is
/// held whole, so a commission is attributed to it too); this only makes a code no venue was expected to send visible, and
/// a node's frame counts the words (`long_asset_words_held`). Cold: reached on a ledger's FIRST tally in an asset, a
/// funding in a long word and a restore, never per fill.
#[cold]
#[inline(never)]
fn long_asset_stated(venue: Venue, asset: vike_model::Asset, what: &'static str) {
    let mut said = LONG_ASSETS_SAID.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if said.contains(&(venue, asset)) {
        return;
    }
    said.push((venue, asset));
    tracing::warn!(
        target: "vike_execution::account",
        %venue,
        asset = %asset,
        what,
        "an amount is stated in an asset code longer than {} bytes: booked as usual and held whole, said once \
         per venue and code; no venue was expected to send one (the node's `long_asset_words_held` counts them)",
        vike_model::Asset::MAX_LEN
    );
}

/// FNV-1a64 over the four fields that IDENTIFY a fill within one account: `(symbol, side,
/// last_qty, last_price)`. Two deliveries of ONE venue execution agree on all four; two DIFFERENT
/// executions sharing a `trade_id` string almost never do. Deliberately excludes
/// `commission`/`ts`/`order_client_id`/`mark_price`: a re-delivery can legitimately restate a commission
/// or a timestamp (binance perp's early TRADE_LITE fill carries no commission, its authoritative
/// twin does), and that must not read as a collision.
///
/// f64s are hashed by `to_bits()` — an identity test, not arithmetic (a non-finite fill is refused
/// by the engine's `numbers_finite` guard before it reaches here). Allocation-free. Never returns
/// [`PRINT_UNKNOWN`] (a computed `0` maps to `1`).
#[inline]
fn fill_print(fill: &FillEvent) -> u64 {
    let mut digest = vike_utility::fnv::Fnv1a64::new();
    digest.write(fill.symbol.as_str().as_bytes());
    digest.write(&(fill.side as i64).to_le_bytes());
    digest.write(&fill.last_qty.to_bits().to_le_bytes());
    digest.write(&fill.last_price.to_bits().to_le_bytes());
    let h = digest.finish();
    if h == PRINT_UNKNOWN { 1 } else { h }
}

/// What [`Account::apply_fill`] DID with the fill it was handed — the money-side answer, reported
/// so a caller can react (deliver `on_fill`, publish, count) without needing its own dedup set.
///
/// Deliberately NOT `#[must_use]`: ignoring it is safe by construction (a [`Self::Duplicate`] moved
/// nothing); a caller CAN observe the refusal, it need not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillFold {
    /// The fill was folded: position, realized PnL, cash and commissions all moved.
    Applied,
    /// REFUSED — this `trade_id` had already been folded into this account, and the fill's
    /// `fill_print` MATCHES the one folded under it: an ordinary re-delivery. Nothing moved, and
    /// [`Account::duplicate_fills_refused`] advanced.
    Duplicate,
    /// REFUSED — this `trade_id` had already been folded, but under a DIFFERENT
    /// `(symbol, side, qty, px)`. That is an id COLLISION, not a re-delivery: a genuine fill has
    /// been dropped. Nothing moved, [`Account::colliding_fills_refused`] advanced, and the fold
    /// logged it at ERROR. The caller cannot recover it — reconcile can.
    Collision,
    /// REFUSED — the fill names another venue than this account's: it was routed to the wrong
    /// engine. Nothing moved (the `trade_id` is not burned either), and the refusal logged at ERROR.
    /// The core's router answers an engine of the event's own venue, so this is the backstop for a
    /// router fault, never an expected outcome.
    ForeignVenue,
    /// REFUSED — the ledger holds a FLOOR (a bounded `Snapshot` left ids out of it, `fill_window`'s module
    /// doc), the fill states NO stamp (`ts <= 0`) and its `trade_id` is not in the ledger: nothing can
    /// prove it new, so it may be a re-delivery of a fill the window dropped. Nothing moved and the id is
    /// not burned; the engine parks it for the operator (`Engine::take_unproven_fills`), never
    /// books it.
    Unproven,
}

impl FillFold {
    /// Whether the fill moved money, without enumerating the refusal reasons.
    pub fn applied(self) -> bool {
        matches!(self, FillFold::Applied)
    }
}

/// What [`Account::apply_commission_correction`] DID with the correction it was handed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommissionFold {
    /// The correction moved the ledger: `charge` is the CHANGE booked into `balance` and `commissions_paid`,
    /// in the account's currency (signed; negative when the commission turned out smaller than booked).
    Applied { charge: f64 },
    /// The total this event states is the one already booked under its `trade_id` (a re-delivery, or
    /// IB repeating a commission it had already sent): nothing moved.
    Unchanged,
    /// REFUSED: no fill under this `trade_id` was folded into this account (it was dropped, belongs to
    /// another account, or the journal that held it was set aside), so a commission for it is a commission for
    /// nothing this ledger holds. Nothing moved; the venue's own record is what reconcile compares.
    UnknownFill,
    /// REFUSED: the adjustment names another venue than this account's (a routing fault). Nothing moved.
    ForeignVenue,
}

/// What the corrections of ONE execution's commission have booked, remembered under its `trade_id`
/// ([`Account::apply_commission_correction`]): the TOTAL extra commission they stated, and what that cost the
/// ledger in the account's currency when it was last booked, so the next correction books only the
/// change and a rate that moved in between does not leave a residue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CommissionBooked {
    /// The `extra_commission` of the last correction applied, in [`Self::asset`].
    pub extra: f64,
    /// The commission currency of [`Self::extra`] (`None` = not surfaced).
    pub asset: Option<vike_model::Asset>,
    /// What [`Self::extra`] has cost `balance` and `commissions_paid` in all, in the account's currency.
    pub charge: f64,
}

/// What ONE fill folded on a book whose figure pays holdings moved, and when ([`Account::recent_fills`]): a figure that
/// lands after it and does not hold it takes it back out of its anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RecentFill {
    /// Its place among every row the account took ([`Account::fills_noted`]): a pass names its own fills by it.
    pub(crate) seq: u64,
    /// The fill's own stamp (`0`: unstamped).
    pub(crate) timestamp_ms: i64,
    /// The engine's clock when it folded (`0`: a fold that names none, held by every figure our clock stamps).
    pub(crate) folded_ms: i64,
    /// What it charged `balance` (its commission, in the ledger's money).
    pub(crate) charge: f64,
    /// What it booked to `realized_pnl`.
    pub(crate) realized: f64,
    /// What it moved [`Account::paid_holdings_cost`] by.
    pub(crate) paid: f64,
    /// Its symbol, and what it moved the book's `Both` position of it by (`0.0`: a confirmed leg, which the venue's
    /// holding never moved by): a wallet frame stamped before it lists that coin without it ([`PaidShortfall`]).
    pub(crate) symbol: Symbol,
    pub(crate) qty: f64,
}

/// **What the venue holds less of a paid long than the book** ([`Account::paid_shortfall`]): the gap in the coin's
/// quantity, the book's less the venue's, as a wallet frame or a pass read it. Negative while a frame already holds a
/// fill the book has not folded (a buy whose frame landed first). Read at the book's size: no more of it is gone than
/// the book holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PaidShortfall {
    pub(crate) symbol: Symbol,
    pub(crate) qty: f64,
    /// The venue's stamp of the frame it was read off: a fill stamped before it is one that frame's coin row holds, and
    /// its fold closes the gap ([`Account::apply_fill`]). `0`: a pass's, or a restored one, which holds no later fill.
    pub(crate) at: i64,
    /// A frame's: when it reached the engine, on our clock (`0`: a fold that names none). A pass whose position read
    /// began no later shrinks it not: the manager reads positions before the balance, so a frame between the two is
    /// newer than the report (`Account::note_paid_shortfall`). `None`: a pass's, or a restored one.
    pub(crate) frame_landed_ms: Option<i64>,
    /// A pass's whose report says the venue holds NONE of the long, no row or a flat one
    /// (`crate::recon::venue_holds_none`): what it became (a payout, nothing) is in the cash, so its gone part counts at
    /// nothing, its loss as well as its gain (`Account::gone_pnl`). `false`: a frame's, a row's that holds some, or a
    /// restored one (the lower way until the next pass).
    pub(crate) holds_none: bool,
}

impl RecentFill {
    /// What equity counts MORE when a figure is taken not to hold this fill than when it is (its commission off `balance`, its
    /// PnL in the realized PnL since, its cost out of what the figure paid): the venue cash it moved, as a trade.
    pub(crate) fn cash_moved(&self) -> f64 {
        self.realized - self.charge - self.paid
    }
}

/// The newest stamp and engine moment of the rows [`RECENT_FILLS_MAX`] dropped: a figure that would need one of them
/// cannot be anchored on the rows kept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DroppedFills {
    pub(crate) timestamp_ms: i64,
    pub(crate) folded_ms: i64,
}

/// The most [`RecentFill`] rows an account keeps. shortcut: past it the oldest row is dropped (`Account::fills_dropped`),
/// and a figure that would need it takes the figure alone (the module doc's cap); upgrade if a venue's frames lag that
/// far or a pass folds that many fills.
pub(crate) const RECENT_FILLS_MAX: usize = 64;

/// **The money a venue figure holds, as it stood before a fold** ([`Account::figure_mark`]): what
/// [`Account::keep_in_figure`] restores when the figure already holds what that fold moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FigureMark {
    balance: f64,
    realized_pnl: f64,
    anchor: Option<f64>,
    paid_cost: f64,
    /// `paid_cost` with what the venue no longer holds of the book in it: whether a fold moved a paid holding at all.
    paid_book: f64,
    paid_at_sync: f64,
}

/// Folds a stream of `FillEvent`s into positions and realized PnL.
#[derive(Debug, Clone)]
pub struct Account {
    pub venue: Venue,
    /// [`Self::venue`]'s word interned once, at construction: the venue half of the coin ledger's key and what a
    /// row that names this account's venue as TEXT writes ([`Self::word_of`]).
    venue_symbol: Symbol,
    /// per-symbol contract values (notional kind plus per-unit factor, decision 0170) of the symbols
    /// whose value is not the default; `contract_value_of` falls back to the legacy scalar as a
    /// `Linear` unit.
    /// Written only by `new`/`restore`, [`Account::admit_contract_value`] and the foreign-quote
    /// installers of `account/fx.rs` (all cold, copy-on-write admissions), behind an `Arc` so
    /// read-models share the grid by pointer-copy ([`Account::contract_value_grid`],
    /// [`crate::VenueBlock::contract_values`]).
    ///
    /// ⚠ **For a symbol quoted in a currency other than the account's this row is the EFFECTIVE value
    /// — the venue's unit times the rate to the account's currency — not the venue's own unit.**
    /// That is what lets every money product on the order path (the fold, the gate, the margin call,
    /// the published block) stay one lookup and stay right with no edit. The venue's own (BASE) unit
    /// lives in the cold fx book, and it is the BASE that [`Account::snapshot`] writes, so nothing
    /// persists the product of a rate that has since moved.
    values: std::sync::Arc<IndexMap<String, vike_model::ContractValue>>,
    /// [`Self::values`] keyed by the INTERNED symbol: what a read by handle ([`Self::contract_value_of_key`]: the
    /// equity walk, the fold, the closed-bar step) looks in, so it reads no text. Rebuilt by every writer of
    /// `values` ([`Self::sync_value_handles`], cold: construction, restore, admissions, the fx installers).
    value_handles: IndexMap<Symbol, vike_model::ContractValue, BuildHasherDefault<WordHash>>,
    /// The stamp of [`Self::values`] and of the fx book's symbols as they stand: new at construction and at every
    /// rewrite of either ([`Self::sync_value_handles`]), drawn from one process-wide counter (a clone shares it until
    /// either side is written; a restored or rebuilt account never repeats an older stamp). What tells a holder of
    /// cached contract values (`Engine`'s valuation slots, the core's bar-step broker) that a value may have changed.
    values_epoch: u64,
    /// How many writes that can move a valuation this account took ([`Self::note_valuation_write`]: a fill, a commission
    /// correction, a funding payment, an account state, a liquidation, a restore, a coin-book switch, a contract
    /// value or rate, a symbol forgotten): with the engine's clock, the key by which the core reuses one strategy
    /// equity across a moment's steps (`vike_core`'s `broker_equity`). A MARK is not counted: the quote lane writes
    /// it and no quote folds while a moment's strategies step, so the count costs the quote fold nothing. Wraps;
    /// nothing orders it, a reader only asks whether it moved.
    valuation_writes: u64,
    /// The per-unit factor of the `Linear` value an unlisted symbol reads (the constructor's scalar).
    default_unit: f64,
    /// Per-symbol RULING margin mode for a position this account OPENS FROM FLAT — the venue's
    /// per-ASSET truth, resolved once at the mount and handed in by the composition root.
    ///
    /// A grid, not a scalar, because the mode is a property of the ASSET:
    /// `VenueCapabilities::default_margin_mode` says `Cross` for hyperliquid, but on an `onlyIsolated`
    /// asset the mode that RULES is `Isolated` (#1087;
    /// `vike_hyperliquid::instrument::symbology::InstrumentRef::effective_margin_mode`).
    ///
    /// SPARSE ON PURPOSE — absent means `Cross`, like [`Self::mult`] for 1.0: the map is EMPTY for
    /// every venue but hyperliquid, and [`Self::default_margin_mode_of`] short-circuits on empty.
    /// It is consulted ONLY when [`Self::fold`] finds no prior entry (open-from-flat).
    ///
    /// IMMUTABLE after construction (written only by [`Account::with_default_margin_modes`]),
    /// behind an `Arc` like [`Self::mult`]. Keyed by the interned symbol (the fold reads it by the fill's handle).
    default_margin_modes:
        std::sync::Arc<IndexMap<Symbol, MarginMode, BuildHasherDefault<WordHash>>>,
    /// The same question for the symbols `Command::AdmitSymbol` ADMITTED (decision 0218): the margin
    /// mode a position opened from flat on an admitted symbol takes, stated by the admission's own
    /// `margin_mode` (an isolated-only perpetual is `Isolated`, a spot pair `Cash`). SPARSE like
    /// [`Self::default_margin_modes`] (absent means `Cross`), consulted FIRST by
    /// [`Self::default_margin_mode_of`], and written only by [`Account::admit_margin_mode`]
    /// (copy-on-write through the `Arc`, cold).
    ///
    /// Unlike the mount's grid it IS snapshotted ([`crate::engine_snapshot::EngineSnapshotAccount::admitted_margin_modes`]):
    /// an admission is runtime state the journal restores with the symbol itself
    /// (`restore_admitted_symbols`), so a restart that kept the symbol and lost its mode would open the next
    /// position on it `Cross` until the node's re-admission landed. Keyed by the interned symbol, like the mount's.
    admitted_margin_modes:
        std::sync::Arc<IndexMap<Symbol, MarginMode, BuildHasherDefault<WordHash>>>,
    pub balance_mode: BalanceMode,
    /// Keyed by the typed `(instrument, side)` and hashed by the venue's byte and the symbol's stored hash
    /// (`WordHash`, seedless), so a lookup by key reads no text and runs no SipHash; insertion order (the order every
    /// equity sum folds the positions in) is the map's, whatever its hasher.
    pub positions: IndexMap<PositionKey, PositionEntry, BuildHasherDefault<WordHash>>,
    /// The index in [`Self::positions`] where the last HASHED lookup found its key: the fold's ([`Self::fold`]) and a
    /// read's past `LINEAR_SCAN_ROWS` ([`PositionProbeLookup::probe`]). An order reads one key two or three times (the
    /// mint's intent, the gate's size) and its fill folds and reads that key again, so every lookup after the first finds
    /// it here with one compare instead of a hash (84 instr a probe on folio-core 100 symbols). A hint, never state:
    /// every reader checks the key AT that index first (a restore, `forget_symbol` or a direct write of the map moves
    /// entries), so it can only find the entry the hash finds. A `Cell`, so a read (`&self`) keeps it.
    position_hot: std::cell::Cell<usize>,
    pub realized_pnl: f64,
    /// gross price PnL per closing portion, in order — a list of PnL floats, NOT `Trade`
    /// round-trip objects (the name avoids that collision; FIX/accounting call these closed PnLs).
    pub closed_pnls: Vec<f64>,
    pub balance: f64,
    /// ADDITIVE per-asset ledger (parity law A1): the raw `(asset, qty)` pairs venue AccountState
    /// events carry, upserted in venue-given order — what the `balance` scalar collapses. Never
    /// read by any fold formula.
    pub balances_by_asset: IndexMap<vike_model::Asset, f64>,
    /// `realized_pnl` at the instant `balance` was last set from, or rolled to, a venue figure
    /// (AUTHORITATIVE sync); `None` = never synced. Realized PnL does not enter `balance` at the fill
    /// in Authoritative mode, so the cash reconcile compares venue cash against
    /// `balance + (realized_pnl - realized_pnl_at_balance_sync)` and a realized trade never
    /// false-flags, and every equity reader adds the same term
    /// ([`Self::realized_since_balance_sync`]). NOT in `EngineSnapshotAccount` (like `mark_meta`): a restore
    /// starts `None`, so the first post-restore pass re-adopts venue cash instead of diffing a stale
    /// baseline. Never read by the fold.
    pub realized_pnl_at_balance_sync: Option<f64>,
    /// **The cost of the holdings an `Authoritative` balance has already PAID for**, at the instant it was last set
    /// from a venue figure ([`Self::anchor_venue_balance`]; [`Self::paid_holdings_cost`] then): a spot coin's or a
    /// share's whole notional left the venue's cash when it was bought, so `balance` holds none of it, and every equity
    /// reader adds it back beside the holding's unrealized PnL ([`Self::equity_all`], `Engine::mode_equity`). Kept, not
    /// re-summed: a buy after the figure is in the unrealized PnL at its cost already (`balance` did not pay it), so the
    /// sum the figure paid is the one taken WITH it. A roll of the local figure leaves it; zero until a venue figure
    /// lands, on every `Delta` book and on a venue whose figure pays nothing (`vike_venues::balance_paid_holdings`).
    /// In `EngineSnapshotAccount` (absent while zero): a restored book's balance is still that figure.
    pub paid_at_balance_sync: f64,
    /// **The stamp of the figure `balance` was last set from** (`0`: unstamped, or none yet): a wallet frame's own (the
    /// venue's clock), a reconcile pass's balance read or a frame a pass proposes (ours: [`Self::figure_by_read`]). A
    /// fill that lands after it, stamped by the venue before it, is kept in it ([`Self::apply_fill`]): whole against a
    /// venue's stamp, the way that reads the lower equity against ours and on a tie with the venue's; an unstamped one
    /// lands as one the figure does not hold. Always `0` on a venue whose figure pays nothing
    /// (`vike_venues::balance_paid_holdings`). NOT snapshotted, like the realized anchor: a restored book waits for its
    /// first figure.
    pub(crate) figure_as_of_ms: i64,
    /// Whether [`Self::figure_as_of_ms`] is OUR clock's (a pass's read), on which a venue's fill stamp orders nothing
    /// for sure. NOT snapshotted.
    pub(crate) figure_by_read: bool,
    /// The fills folded on this `Authoritative` book, newest last ([`RecentFill`]), on a venue whose figure pays
    /// holdings: what each moved, its stamp and when it reached the core, so every figure that lands is anchored on what
    /// it holds of them ([`Self::anchor_venue_balance`], [`Self::anchor_pass_balance`]). Not pruned by a figure (an older
    /// one may still land); at most [`RECENT_FILLS_MAX`]. Empty on every `Delta` book. NOT snapshotted.
    pub(crate) recent_fills: std::collections::VecDeque<RecentFill>,
    /// How many rows [`Self::recent_fills`] has taken in all: the pass that folds its own fills before its figure names
    /// the first of them by it ([`Self::fills_noted`]).
    pub(crate) fills_noted: u64,
    /// What the cap dropped of [`Self::recent_fills`] (`None`: nothing yet).
    pub(crate) fills_dropped: Option<DroppedFills>,
    /// **This venue's figure counts no paid holding until a reconcile pass reads it**
    /// (`vike_venues::balance_paid_holdings_wait_for_pass`: bybit, whose wallet frames do not say whether they are a
    /// unified account's, which pays a spot coin, or a classic account's `CONTRACT` wallet, which does not): a figure
    /// before that is anchored with nothing paid, and the gate charges no holding whole. A pass's figure (the unified
    /// wallet's read) clears it ([`Self::anchor_pass_balance`], [`Self::roll_local_figure`]). NOT snapshotted: a
    /// restored book waits for its first pass again, unless its snapshot carries a paid cost, which only a proven
    /// figure anchors.
    pub(crate) holdings_unproven: bool,
    /// **What the venue no longer holds of the paid holdings** (a coin withdrawn or sold by hand, which the book drops
    /// only at an operator's confirm): per symbol, the [`PaidShortfall`] the last wallet frame listing its coin
    /// (`Self::note_frame_shortfall`) or the last pass (`Self::note_paid_shortfall`; never one read before a newer
    /// frame) found. Its cost is out of [`Self::paid_holdings_cost`], so no figure counts it as paid and `diff_balance`
    /// raises nothing for it, and its gain is out of equity, its loss too where a pass found the venue holds none
    /// ([`Self::gone_pnl`], [`PaidShortfall::holds_none`]); a confirmed row on the symbol closes it by what its leg
    /// moved ([`Self::settle_confirmed_leg`]). In `EngineSnapshotAccount` (absent while empty), its frame stamps not.
    pub(crate) paid_shortfall: Vec<PaidShortfall>,
    /// **The share of each `Cash` holding the venue takes as COLLATERAL**, as the venue's own balance row last stated it
    /// on a reconcile pass (`vike_model::PositionStatusReport::collateral_rate`, [`Self::note_collateral_rates`]):
    /// every stated rate, clamped to 0..=1, per symbol (a stated 0 too). A holding with no row here is not collateral
    /// ([`Self::collateral_rate_of`]: 0): the cross pool the margin clock judges leaves its unpledged part out
    /// ([`Self::collateral_excluded_priced`]), while equity counts it whole; while the account's start waits for its
    /// first pass, on a venue whose pass states rates, the clock counts it whole (the owner's word of 2026-12-28).
    /// Empty on every account whose venue states no rate. In `EngineSnapshotAccount` (absent while empty).
    pub(crate) collateral_rates: Vec<(Symbol, f64)>,
    /// The base coin of each spot pair a wallet frame was read against, by the quote it was read with (`None`: the
    /// symbol does not end in that quote): typed from the symbol's word once ([`Self::spot_base`]), never per frame. NOT
    /// snapshotted.
    spot_bases: Vec<(Symbol, vike_model::Asset, Option<vike_model::Asset>)>,
    /// The symbols whose whole PRICE this venue's cash figure pays at the trade, beside the `Cash` holdings
    /// (`vike_venues::balance_pays_premium`: a deribit USDC option's premium): typed once where the symbol enters
    /// the engine (`Engine::new`, `Engine::push_extra_symbol`), never read off a name after. Empty on every other
    /// account. NOT snapshotted: re-derived from the symbol at each entry.
    pub(crate) premium_paid: Vec<Symbol>,
    /// How many more reconcile passes may take the venue's figure because of a fill or a liquidation
    /// this account refused to fold ([`Self::note_unfolded_cash`]). Zero on every account until one
    /// happens. Derived from journaled events, so a replay rebuilds it; NOT in `EngineSnapshotAccount`: a
    /// restored account's first pass adopts the venue's figure anyway.
    unfolded_cash_passes: u8,
    /// PRIVATE ON PURPOSE — the only way in is [`Account::set_mark_from`], which carries the
    /// precedence law (see [`MarkSource`]); a `pub` field is how the law got bypassed. Read it
    /// back with [`Account::mark_of`] / [`Account::marks_iter`]. ⚠ An ENGINE's account holds here its venue marks,
    /// a restored price and the PLACE of every key that took a price; a bar close or a tick lives in the engine's
    /// board cell (decision 0309 as amended 2026-12-02), so an engine's account mark is `Engine::account_mark`, never
    /// this slot alone.
    marks: IndexMap<InstrumentKey, f64, BuildHasherDefault<WordHash>>,
    /// Per-symbol provenance of the CURRENT [`Self::marks`] entry: which concept wrote it and
    /// the CORE-clock ms at which it was observed. Not in `EngineSnapshotAccount` (derived from
    /// non-journaled market data, like `marks`): a restore starts with an unowned slot and the
    /// next writer of any source wins — the safe degradation of a venue with no mark stream.
    mark_meta: IndexMap<InstrumentKey, (MarkSource, i64), BuildHasherDefault<WordHash>>,
    /// The key [`Account::set_mark_from`] last found or wrote, with its index in [`Self::marks`] and in
    /// [`Self::mark_meta`]: a feed writes one symbol close after close, so the next write of that symbol finds
    /// both entries by index, with no intern and no hash. A hint, never state: the writer checks that both
    /// indices still hold the key (`forget_symbol` and a restore move entries) before it uses them.
    mark_hot: Option<(InstrumentKey, usize, usize)>,
    /// How long a STREAMED venue mark ([`MarkSource::VenueMark`]) keeps ownership of a symbol's
    /// mark slot, in CORE-clock ms. Set by the runtime from `CoreConfig::mark_staleness_ms`; the
    /// default matches it so a standalone `Account` (backtest, tests, bridges) behaves the same.
    mark_staleness_ms: i64,
    /// The ownership window for a RECONCILE mark ([`MarkSource::ReconcileMark`]), longer than
    /// `mark_staleness_ms` (see [`MarkSource`]'s "PER-SOURCE WINDOWS"). Set by the runtime from
    /// `CoreConfig::reconcile_mark_staleness_ms`.
    reconcile_staleness_ms: i64,
    pub funding_paid: f64,
    /// cumulative signed commission (>0 net cost, <0 net rebate)
    pub commissions_paid: f64,
    /// ADDITIVE per-asset commission attribution (parity law A1): the per-asset twin of `commissions_paid`,
    /// keyed by the fill's commission currency, SAME sign (>0 paid, <0 rebate). SEPARATE from
    /// `balances_by_asset` (the holdings mirror only venue snapshots write), so a commission never
    /// masquerades as a negative holding. Populated only when the venue surfaced
    /// `commission_asset`; never read by any fold formula.
    /// Keyed by the fill's [`vike_model::Asset`] and hashed as one word (`WordHash`), so a fill's commission
    /// tally runs no SipHash and compares no text.
    pub commissions_by_asset: IndexMap<vike_model::Asset, f64, BuildHasherDefault<WordHash>>,
    /// THE fee-adjustment ledger: for every execution whose commission was corrected AFTER its fill
    /// (`Event::CommissionCorrection`), what the corrections have booked so far ([`CommissionBooked`]). PRIVATE ON
    /// PURPOSE, like [`Self::seen_fill_ids`]: the only way in is [`Account::apply_commission_correction`].
    /// A `BTreeMap`: it feeds no f64 fold, and its snapshot (`EngineSnapshotAccount::commission_corrected`) is the
    /// canonical, sorted list. Sparse: empty on every account until a commission is corrected, and then
    /// absent from the snapshot, so no existing journal or `state_hash` byte moves. UNBOUNDED on
    /// purpose, for the reason the fill ledger is, and tiny: one row per CORRECTED execution.
    commission_corrected: std::collections::BTreeMap<String, CommissionBooked>,
    /// THE fill-dedup ledger — every `trade_id` this account has already folded. PRIVATE ON PURPOSE
    /// (the `marks` doctrine): the only way a fill reaches the money is [`Account::apply_fill`],
    /// which consults this first. Read it back with [`Account::seen_fill_ids`]; pre-load it with
    /// [`Account::seed_seen_fill_ids`].
    ///
    /// A hash map, unlike the rest of this type: it feeds NO f64 fold, and the one place its order
    /// would escape (`EngineSnapshot::seen_trade_ids`) is sorted where it is written. `trade_id -> (`[`fill_print`] of
    /// the fill folded under it ([`PRINT_UNKNOWN`] for a seeded entry), the engine day it was folded on
    /// (`fill_window::day_of`, what a bounded snapshot windows the ledger by))`. A [`TradeIdLedger`],
    /// not a std map, so the insert that grows it never rehashes every id on the core thread
    /// (`trade_id_ledger`'s module doc).
    seen_fill_ids: TradeIdLedger<(u64, u32)>,
    /// The FLOOR of a ledger restored from a bounded snapshot (`fill_window`'s module doc): a fill stamped
    /// before it is refused, because the snapshot left out the ids of that time and its re-delivery cannot be
    /// told from a new fill. `None` for every ledger that left nothing out (and every one in a process that
    /// never restored one). Set only by [`Self::seed_fill_ledger`].
    fill_floor_ms: Option<i64>,
    /// Count of fills REFUSED by [`Account::apply_fill`] as already-folded duplicates.
    ///
    /// ⚠ **A large value here is NORMAL on several venues, not a fault signal.** Duplicate delivery
    /// is designed-in: bybit emits every execution twice (`execution.fast` then the authoritative
    /// `execution`), binance perp emits an early fill and its authoritative twin sharing one `t`,
    /// hyperliquid re-sends its whole `userFills` snapshot on every reconnect, alpaca re-delivers
    /// across its `since_id` boundary. What means something is a CHANGE in its rate. No
    /// per-duplicate log: that would be a per-message log on the hot fold.
    pub duplicate_fills_refused: u64,
    /// Count of fills refused under an ALREADY-FOLDED `trade_id` whose `fill_print` DISAGREED —
    /// `trade_id` collisions, each a genuine fill this account dropped.
    ///
    /// ⚠ **Unlike [`Self::duplicate_fills_refused`], any nonzero value here is a fault**, one that
    /// UNDERSTATES the position: the dedup key is too narrow for the producer (binance/aster `t`
    /// and okx `tradeId`, per-SYMBOL sequences, on a multi-symbol engine). The cure is at the PRODUCER (qualify the id)
    /// or reconcile; this counter makes the loss visible. Each occurrence is logged at ERROR — a
    /// fault transition, not per-message noise.
    pub colliding_fills_refused: u64,
    /// The multi-currency half of the ledger (`account/fx.rs`'s module doc): `None` — one pointer,
    /// no allocation — for every account without a symbol quoted in a currency other than its own,
    /// which is every account until a foreign-quoted symbol is admitted. The fold never reads it;
    /// the per-order, per-publish and snapshot paths test it for `None` before anything else.
    fx: Option<Box<fx::AccountLedgerFx>>,
    /// **A COIN LEDGER** (decision 0258): the instrument of the engine's MOUNTED inverse contract, whose
    /// price values the coin. `Some` makes `balance`, `realized_pnl`, `closed_pnls`, `commissions_paid` and
    /// `funding_paid` amounts of the contract's settle coin, and every equity reader multiplies them by that
    /// price ([`Self::coin_equity`]). `None` for every other account (written only by
    /// [`Self::set_coin_books`] and `restore`), so a linear ledger pays one `Option` test where it reads it.
    coin: Option<InstrumentKey>,
    /// A COIN LEDGER's last journaled fill price of its contract (0.0 = none yet): the price
    /// [`Self::coin_tolerance`] converts the reconcile floor at, because the reconcile pass is a journaled
    /// command and may not read a mark. Folded from fills, carried in the snapshot's coin books.
    coin_price: f64,
}

impl Account {
    pub fn new(
        multiplier: f64,
        venue: Venue,
        values: Option<IndexMap<String, vike_model::ContractValue>>,
        balance_mode: BalanceMode,
    ) -> Self {
        let values = values.unwrap_or_default();
        let value_handles = value_handles_of(&values);
        Account {
            venue,
            venue_symbol: Symbol::new(venue.word()),
            values: std::sync::Arc::new(values),
            value_handles,
            values_epoch: next_stamp(),
            valuation_writes: 0,
            default_unit: multiplier,
            default_margin_modes: std::sync::Arc::new(IndexMap::default()),
            admitted_margin_modes: std::sync::Arc::new(IndexMap::default()),
            balance_mode,
            positions: IndexMap::default(),
            position_hot: std::cell::Cell::default(),
            realized_pnl: 0.0,
            closed_pnls: Vec::new(),
            balance: 0.0,
            balances_by_asset: IndexMap::new(),
            realized_pnl_at_balance_sync: None,
            paid_at_balance_sync: 0.0,
            figure_as_of_ms: 0,
            figure_by_read: false,
            recent_fills: std::collections::VecDeque::new(),
            fills_noted: 0,
            fills_dropped: None,
            holdings_unproven: vike_venues::balance_paid_holdings_wait_for_pass(venue),
            paid_shortfall: Vec::new(),
            collateral_rates: Vec::new(),
            spot_bases: Vec::new(),
            premium_paid: Vec::new(),
            unfolded_cash_passes: 0,
            marks: IndexMap::default(),
            mark_meta: IndexMap::default(),
            mark_hot: None,
            mark_staleness_ms: DEFAULT_MARK_STALENESS_MS,
            reconcile_staleness_ms: DEFAULT_RECONCILE_STALENESS_MS,
            funding_paid: 0.0,
            commissions_paid: 0.0,
            commissions_by_asset: IndexMap::default(),
            commission_corrected: std::collections::BTreeMap::new(),
            seen_fill_ids: TradeIdLedger::default(),
            fill_floor_ms: None,
            duplicate_fills_refused: 0,
            colliding_fills_refused: 0,
            fx: None,
            coin: None,
            coin_price: 0.0,
        }
    }

    /// `venue`'s word as an interned handle, what a row that names a key's venue as TEXT writes (the published read
    /// model's; an engine snapshot's rows are typed since journal format 41's step): this account's own as its kept
    /// handle (one byte compare, no intern), any other interned.
    #[inline]
    pub fn word_of(&self, venue: Venue) -> Symbol {
        if venue == self.venue { self.venue_symbol } else { Symbol::new(venue.word()) }
    }

    /// **Make this account a COIN LEDGER when `symbol`, the engine's mounted one, is an inverse contract**
    /// (decision 0258): its money is then kept in the contract's settle coin and valued at `symbol`'s price.
    /// Called by `Engine::new` (so `from_snapshot` too); a no-op for a linear mount, for an account
    /// that holds a foreign-quoted symbol (that ledger is the account's currency, decision 0183) and for one
    /// that already is a coin ledger (restored from a snapshot that carried its coin books).
    ///
    /// An account that BECOMES one starts its money at zero: a fresh account holds none, and one restored from a
    /// snapshot written before coin books holds dollars, which are not read (no migration). Positions stay.
    pub fn set_coin_books(&mut self, symbol: Symbol) {
        self.note_valuation_write();
        if self.coin.is_some()
            || self.fx.is_some()
            || self.contract_value_of_key(symbol).kind != vike_model::NotionalKind::Inverse
        {
            return;
        }
        self.balance = 0.0;
        self.realized_pnl = 0.0;
        self.closed_pnls.clear();
        self.commissions_paid = 0.0;
        self.funding_paid = 0.0;
        self.realized_pnl_at_balance_sync = None;
        self.paid_at_balance_sync = 0.0;
        self.figure_as_of_ms = 0;
        self.figure_by_read = false;
        self.recent_fills.clear();
        self.fills_dropped = None;
        self.paid_shortfall.clear();
        self.coin = Some(InstrumentKey { venue: self.venue, symbol });
    }

    /// The instrument whose price values this COIN LEDGER's money ([`Self::set_coin_books`]), or `None`.
    #[inline]
    pub fn coin_key(&self) -> Option<InstrumentKey> {
        self.coin
    }

    /// **A coin ledger's equity in the account's currency** (decision 0258): the coin cash times `rate` (the
    /// account-currency value of ONE settle coin) plus the unrealized PnL, which is already in that currency.
    /// `Delta`: `seed + (balance + realized)·rate + unrealized`; `Authoritative`: `(balance + realized since
    /// the balance sync)·rate + unrealized`. A `rate` of 0.0 (an unpriced coin) values the coin at nothing.
    #[inline]
    pub fn coin_equity(&self, seed: f64, unrealized: f64, rate: f64) -> f64 {
        if self.balance_mode == BalanceMode::Authoritative {
            (self.balance + self.realized_since_balance_sync()) * rate + unrealized
        } else {
            seed + (self.balance + self.realized_pnl) * rate + unrealized
        }
    }

    /// **The reconcile balance tolerance in this ledger's unit** (decision 0258). A dollar ledger's is `tolerance` as it
    /// is. A COIN LEDGER's absolute floor is the dollar floor converted at its last journaled fill price, so it is no
    /// looser than the dollar floor at that price (1 USD at 60,000 is 0.0000167 BTC, where the bare figure read 1
    /// BTC); with no fill yet it is zero and the relative band (1 bp of the wallet) alone decides. A pure function
    /// of folded state: the pass is journaled, so a refold judges it alike.
    pub fn coin_tolerance(
        &self,
        tolerance: crate::recon::ReconcileBalanceTolerance,
    ) -> crate::recon::ReconcileBalanceTolerance {
        if self.coin.is_none() {
            return tolerance;
        }
        let abs_floor =
            if self.coin_price > 0.0 { tolerance.abs_floor / self.coin_price } else { 0.0 };
        crate::recon::ReconcileBalanceTolerance { abs_floor, ..tolerance }
    }

    /// Pre-load the fill-dedup ledger from a durable source, as bare ids (no fold day, no floor).
    /// The cold-start half of the guard: without a seed a restart re-folds whatever venue history
    /// the first resync / reconnect snapshot hands it.
    ///
    /// ⚠ No production path calls it, nor `Engine::seed_seen_trade_ids`, its one non-test caller: a
    /// journaled restart seeds through `Account::seed_fill_ledger` instead (from the restored
    /// `EngineSnapshot`, each id at its fold day, with the snapshot's floor), and with the journal
    /// off nothing seeds the ledger. Seeded entries carry [`PRINT_UNKNOWN`], so a refusal against
    /// one is a plain duplicate, never a collision. Each id is held in the form it is handed
    /// (`trade_id_ledger`'s module doc).
    pub fn seed_seen_fill_ids<I: IntoIterator<Item = TradeId>>(&mut self, ids: I) {
        self.seen_fill_ids.extend(ids.into_iter().map(|id| (id, (PRINT_UNKNOWN, 0))));
    }

    /// The restore's seed: `ids` (each in the form its snapshot was read in, keyed in the engine's table) with the
    /// day each was folded on (`fill_window::restored`), and the `floor` the snapshot stated, kept when it is later
    /// than the one this ledger holds (a floor only moves forward).
    pub(crate) fn seed_fill_ledger(
        &mut self,
        ids: impl IntoIterator<Item = (TradeId, u32)>,
        floor: Option<i64>,
    ) {
        self.seen_fill_ids.extend(ids.into_iter().map(|(id, day)| (id, (PRINT_UNKNOWN, day))));
        self.fill_floor_ms = self.fill_floor_ms.max(floor);
    }

    /// The window a snapshot keeps of the ledger (`window` days or all of it, `fill_window::FillWindow`) and the floor
    /// it states: the floor this ledger holds, or, once a bounded snapshot leaves an id out, the window's own (the
    /// later of the two, so a floor never moves back, a window widened since included).
    pub(crate) fn fill_window(
        &self,
        window: Option<u32>,
    ) -> (fill_window::FillWindow, Option<i64>) {
        let w = fill_window::FillWindow::of(
            || self.seen_fill_ids.iter().map(|(_, &(_, day))| day),
            window,
        );
        let floor = match (w.newest, window) {
            (Some(n), Some(days)) if w.left_out || self.fill_floor_ms.is_some() => {
                self.fill_floor_ms.max(Some(fill_window::floor_ms(n, days)))
            }
            _ => self.fill_floor_ms,
        };
        (w, floor)
    }

    /// Every `(id, fold day)` the ledger holds, in no order: a snapshot's (`Engine::journal_snapshot_unsorted`).
    pub(crate) fn fill_entries(&self) -> impl Iterator<Item = (&TradeId, u32)> {
        self.seen_fill_ids.iter().map(|(id, &(_, day))| (id, day))
    }

    /// The fold day the ledger holds `id` at, `id` as the ledger holds it: the FSM set's keys, which a snapshot asks
    /// it by.
    pub(crate) fn fill_day(&self, id: &TradeId) -> Option<u32> {
        self.seen_fill_ids.get(id).map(|&(_, day)| day)
    }

    /// The floor a restored ledger refuses fills before ([`Self::seed_fill_ledger`]), `None` when it has none.
    pub fn fill_floor_ms(&self) -> Option<i64> {
        self.fill_floor_ms
    }

    /// Whether a fill stamped `ts` is PROVEN older than this ledger remembers: it holds a floor, the fill states a
    /// stamp and the stamp is before the floor. [`Self::apply_fill`] refuses such a fill unless its id is in the
    /// ledger, and the reconcile pass does not read such a row.
    #[inline]
    pub fn before_fill_floor(&self, ts: i64) -> bool {
        self.fill_floor_ms.is_some_and(|floor| ts > 0 && ts < floor)
    }

    /// Whether a fill stamped `ts` CANNOT be proven new: this ledger holds a floor and the fill states no stamp
    /// (`ts <= 0`, a venue frame that omitted its time field). [`Self::apply_fill`] refuses such a fill unless its
    /// id is in the ledger ([`FillFold::Unproven`]).
    #[inline]
    pub fn unprovable_fill(&self, ts: i64) -> bool {
        self.fill_floor_ms.is_some() && ts <= 0
    }

    /// Take `floor` as this ledger's floor when it is later than the one it holds (a floor only moves forward):
    /// the core calls it with the floor each `Snapshot` it writes states, so the process judges a fill as a restart
    /// from that `Snapshot` would (`vike_core`'s `write_snap`).
    pub fn adopt_fill_floor(&mut self, floor: Option<i64>) {
        self.fill_floor_ms = self.fill_floor_ms.max(floor);
    }

    /// Every `trade_id` in the fill-dedup ledger, read-only (snapshots, the reconcile `ReconcileLocalView`,
    /// tests). An iterator, so the fingerprint stays private to this type.
    pub fn seen_fill_ids(&self) -> impl Iterator<Item = &TradeId> {
        self.seen_fill_ids.keys()
    }

    /// Test seam: how many ids the largest ONE hash table of the fill ledger has room for, which bounds
    /// how many ids one insert can rehash.
    #[cfg(test)]
    pub(crate) fn fill_ledger_largest_table(&self) -> usize {
        self.seen_fill_ids.largest_table()
    }

    /// Whether `trade_id` has already been folded into this account. The membership question on its
    /// own, for a caller that has an id and no fill (the reconcile `diff` shape).
    /// How often: once per fill a book's dedup or a reconcile pass asks about, and on a fill's drop.
    pub fn has_folded_fill(&self, trade_id: &TradeId) -> bool {
        self.seen_fill_ids.contains_key(trade_id)
    }

    /// Whether THIS execution has been folded: the ledger holds its `trade_id` with its own
    /// fingerprint (`fill_print`: symbol, side, qty, price), so a colliding id that folded another
    /// symbol's or another order's fill answers `false`, and so does a seeded entry
    /// ([`PRINT_UNKNOWN`]) and a re-delivery whose qty or price re-encoded. The reconcile pass's
    /// precise clear of a held `MissingFill` asks it (`vike_core`'s `clear_folded_missing_fills`).
    /// How often: once per held `MissingFill` a reconcile pass reads.
    pub fn has_folded_this_fill(&self, fill: &FillEvent) -> bool {
        self.seen_fill_ids.get(&fill.trade_id).map(|&(print, _)| print) == Some(fill_print(fill))
    }
}

/// The money of a snapshot in the unit it was kept in: its coin books when it carries them (decision 0258), else
/// its dollar fields.
struct Money<'a> {
    balance_mode: BalanceMode,
    balance: f64,
    realized_pnl: f64,
    closed_pnls: &'a [f64],
    funding_paid: f64,
    commissions_paid: f64,
}

impl<'a> Money<'a> {
    fn of(snap: &'a crate::engine_snapshot::EngineSnapshotAccount) -> Self {
        match &snap.coin {
            Some(c) => Money {
                balance_mode: c.balance_mode,
                balance: c.balance,
                realized_pnl: c.realized_pnl,
                closed_pnls: &c.closed_pnls,
                funding_paid: c.funding_paid,
                commissions_paid: c.commissions_paid,
            },
            None => Money {
                balance_mode: snap.balance_mode,
                balance: snap.balance,
                realized_pnl: snap.realized_pnl,
                closed_pnls: &snap.closed_pnls,
                funding_paid: snap.funding_paid,
                commissions_paid: snap.commissions_paid,
            },
        }
    }
}

/// The snapshot's per-asset commission tallies back into the ledger's map, each one in a long word said as its booking was.
fn commissions_by_asset_of(
    venue: Venue,
    snap: &crate::engine_snapshot::EngineSnapshotAccount,
) -> IndexMap<vike_model::Asset, f64, BuildHasherDefault<WordHash>> {
    for (asset, _) in snap.commissions_by_asset.iter().filter(|(asset, _)| asset.is_long()) {
        long_asset_stated(venue, *asset, "restored commission tally");
    }
    snap.commissions_by_asset.iter().cloned().collect()
}

/// The snapshot's fee-correction rows back into the ledger's map.
fn commission_corrected_of(
    snap: &crate::engine_snapshot::EngineSnapshotAccount,
) -> std::collections::BTreeMap<String, CommissionBooked> {
    snap.commission_corrected
        .iter()
        .map(|(id, extra, asset, charge)| {
            let asset = vike_model::Asset::from_word(asset);
            (id.clone(), CommissionBooked { extra: *extra, asset, charge: *charge })
        })
        .collect()
}

#[cfg(test)]
mod account_tests;

#[cfg(test)]
mod mark_law_tests;

#[cfg(test)]
mod fill_dedup_tests;

#[cfg(test)]
mod commission_correction_tests;
