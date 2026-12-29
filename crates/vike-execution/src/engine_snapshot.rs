//! EngineSnapshot — the full-OMS-state DTO written into the journal as a `Snapshot` record
//! (exchange-core "snapshot-as-command"). Maps become ordered Vecs (tuple keys are not
//! JSON-object-safe; IndexMap insertion order is state); dedup sets are SORTED by text where they are written
//! ([`EngineSnapshot::sort_trade_ids`], the canonical form). `state_hash` = FNV-1a64 over the canonical serde_json
//! bytes — the determinism fence.

use serde::{Deserialize, Serialize};

use crate::BalanceMode;
use crate::account::PositionEntry;
use vike_marketdata::Symbol;
use vike_model::OrderRecord;
use vike_model::RiskLimits;
use vike_model::TradingState;
use vike_model::events::{PositionSide, TradeId};

mod state_hash_formatter;
pub use state_hash_formatter::StateHashFormatter;

/// The suffix of a STAND-IN engine's route-key WORD ([`crate::Engine::stand_in`]): until journal format 40 a
/// `Snapshot` wrote `binance` as `binance#stopped` for a STOPPED primary engine a newer engine of the account
/// replaced (decision 0169), and the no-account placeholder as `no-account#stopped` ([`NO_ACCOUNT_WORD`],
/// `vike_core`'s `NO_ACCOUNT_ROUTE_KEY`, decision 0283). Since format 40 the snapshot holds the account and
/// [`EngineSnapshot::stand_in`]; the word stays what an older record holds ([`EngineSnapshot::read_route_word`]),
/// what [`state_hash`] hashes ([`EngineSnapshot::route_word`]) and what a note names. The boot restore skips such
/// a snapshot BY DESIGN (no engine of the next boot is its account's book), so that skip is an expected `info`,
/// not a `warn`. No account key's word carries it: a label is `[A-Z0-9]+`.
pub const RETIRED_ROUTE_KEY_SUFFIX: &str = "#stopped";

/// The account word the no-account placeholder (`vike_core`'s `NO_ACCOUNT_ROUTE_KEY`: `Venue::User`'s default
/// account, a stand-in) was journaled under before format 40, before [`RETIRED_ROUTE_KEY_SUFFIX`]: what
/// [`state_hash`] still hashes it as. It names no account, so an older record's word reads back the snapshot's own
/// venue's default account.
pub const NO_ACCOUNT_WORD: &str = "no-account";

/// WIRE NOTE: `positions`/`marks` are keyed by their OWN flat tuples, the [`vike_model::Venue`] and the symbol
/// (`(venue, symbol, side)` and `(venue, symbol)`), never by the account's in-memory [`crate::PositionKey`] or
/// [`vike_model::InstrumentKey`] (no serde), and `commissions_by_asset` by the inline [`vike_model::Asset`]: `Venue`, `Symbol`
/// and `Asset` write their text and `PositionSide` serializes to `"BOTH"/"LONG"/"SHORT"` (`rename_all = "UPPERCASE"`),
/// so this DTO's JSON — and with it the [`state_hash`] determinism fence — is byte-for-byte the `String`-keyed shape's.
/// Every venue and symbol here is TYPED since journal format 41's step (the owner's rule: the journal and the
/// snapshot carry typed values, never words): a row's venue word is read once, where the snapshot is read
/// ([`position_rows`], [`mark_rows`]). Pinned by `tests::account_snapshot_key_wire_is_byte_identical`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineSnapshotAccount {
    /// The account's venue, written as its word (the bytes the `String` wrote, so [`state_hash`] does not move) and
    /// read by [`snapshot_venue_word`].
    #[serde(deserialize_with = "snapshot_venue_word")]
    pub venue: vike_model::Venue,
    /// The per-unit factor of every LINEAR contract value that is not the default (`ContractValue`
    /// `Linear`; the name and the JSON are the scalar grid's, unchanged).
    pub mult: Vec<(Symbol, f64)>,
    /// The per-unit factor of every INVERSE contract value (decision 0170). Sparse on purpose: empty
    /// for every engine without an inverse symbol, and then ABSENT from the canonical JSON, so the
    /// [`state_hash`] of such an engine is byte-for-byte what it was before this field existed and a
    /// snapshot written before it decodes (`default`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inverse: Vec<(Symbol, f64)>,
    /// The multi-currency half of the ledger: which symbols are quoted in a currency other than the
    /// account's, and the rate of each such currency. `mult` and `inverse` above keep the BASE value
    /// of those symbols (the venue's own unit, never multiplied by a rate), so a restore recomputes
    /// the effective value from base and rate with the same function and a rate change leaves no
    /// divide-back rounding in the snapshot. Sparse on purpose: `None` for every account without a
    /// foreign-quoted symbol, and then ABSENT from the canonical JSON, so the [`state_hash`] of such
    /// an engine is byte-for-byte what it was before this field existed and a snapshot written
    /// before it decodes (`default`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fx: Option<EngineSnapshotFx>,
    /// The margin mode an ADMITTED symbol opens its next position in, when that is not the type default
    /// (`Cross`): `(symbol, mode)` in admission order, written by `Command::AdmitSymbol`'s own
    /// `margin_mode` (decision 0218). Sparse on purpose: empty for every engine that was never admitted a
    /// symbol of another mode (every venue but hyperliquid), and then ABSENT from the canonical JSON, so the
    /// [`state_hash`] of such an engine is byte-for-byte what it was before this field existed and a
    /// snapshot written before it decodes (`default`). The MOUNT's own grid (`Account::with_default_margin_modes`)
    /// is configuration and is not here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub admitted_margin_modes: Vec<(Symbol, vike_model::MarginMode)>,
    pub mult_default: f64,
    pub balance_mode: BalanceMode,
    /// Keyed by `(venue, symbol, side)`, the venue written as its word (the bytes the interned word wrote, so
    /// [`state_hash`] does not move) and read by [`position_rows`].
    #[serde(deserialize_with = "position_rows")]
    pub positions: Vec<((vike_model::Venue, Symbol, PositionSide), PositionEntry)>,
    pub realized_pnl: f64,
    pub closed_pnls: Vec<f64>,
    pub balance: f64,
    /// Keyed by the balance's [`vike_model::Asset`], written as its word. A row whose word no `Asset` holds is
    /// dropped on read, as [`Self::commissions_by_asset`]'s is: the holdings mirror feeds no fold.
    #[serde(deserialize_with = "asset_rows")]
    pub balances_by_asset: Vec<(vike_model::Asset, f64)>,
    /// Keyed by `(venue, symbol)`, the venue written as its word (the bytes the interned word wrote; not hashed:
    /// [`state_hash`] clears the marks) and read by [`mark_rows`], so a restore compares venues, never words.
    #[serde(deserialize_with = "mark_rows")]
    pub marks: Vec<((vike_model::Venue, Symbol), f64)>,
    pub funding_paid: f64,
    pub commissions_paid: f64,
    /// Keyed by the commission's [`vike_model::Asset`], written as its word (the bytes the interned name wrote). A
    /// row whose word no `Asset` holds is dropped on read, never a refused snapshot: the tally feeds no fold.
    #[serde(deserialize_with = "asset_rows")]
    pub commissions_by_asset: Vec<(vike_model::Asset, f64)>,
    /// What the corrections of an execution's commission have booked (`Event::CommissionCorrection`, decision 0238), one
    /// `(trade_id, extra commission, its currency, what it cost in the account's currency)` row per
    /// corrected execution, sorted by trade id: the ledger that makes a correction book ONCE across a
    /// restore. Sparse on purpose: empty for every account that never had a commission corrected, and then
    /// ABSENT from the canonical JSON, so the [`state_hash`] of such an engine is byte-for-byte what
    /// it was before this field existed and a snapshot written before it decodes (`default`).
    /// The currency is the commission asset's word, `""` when none was stated (`vike_model::asset_word`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commission_corrected: Vec<(String, f64, String, f64)>,
    /// A COIN LEDGER's money (decision 0258), and then the dollar fields above say nothing was booked (`Delta`,
    /// zeros), so a build that predates this field reads a fresh inverse book and never a coin amount as dollars.
    /// Sparse on purpose: `None` for every other account, and then ABSENT from the canonical JSON, so the
    /// [`state_hash`] of such an engine is byte-for-byte what it was before this field existed and a snapshot
    /// written before it decodes (`default`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coin: Option<EngineSnapshotCoin>,
    /// What an `Authoritative` balance has already paid for (`crate::Account::paid_at_balance_sync`), so a restored
    /// book values its spot coins and shares whole before its first reconcile pass. Sparse on purpose: `0.0` on every
    /// account that holds no such holding at its last venue figure (every `Delta` book, every perpetual), and then
    /// ABSENT from the canonical JSON, so the [`state_hash`] of such an engine is byte-for-byte what it was before this
    /// field existed and a snapshot written before it decodes (`default`).
    #[serde(default, skip_serializing_if = "f64_is_zero")]
    pub paid_at_balance_sync: f64,
    /// What the venue holds less of a paid long than the book, per symbol (`crate::Account::paid_shortfall`'s quantity):
    /// so a restored book's next figure counts no withdrawn or hand-sold coin as paid before the first pass. Sparse on
    /// purpose: empty on every account whose venue holds what its book does, and then ABSENT from the canonical JSON,
    /// so the [`state_hash`] of such an engine is byte-for-byte what it was before this field existed and a snapshot
    /// written before it decodes (`default`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paid_shortfall: Vec<(Symbol, f64)>,
    /// The collateral rate the venue last stated per held coin (`crate::Account::collateral_rates`), so a restored book's
    /// margin clock judges the cross pool as before the restart until the first pass states them again. Sparse on
    /// purpose: empty on every account whose venue states no rate (a stated 0 is kept: the restart window then judges
    /// that coin 0), and then ABSENT from the canonical JSON, so the [`state_hash`] of such an engine is byte-for-byte
    /// what it was before this field existed and a snapshot written before it decodes (`default`: no rate kept, so on
    /// okx and bybit the clock counts every coin whole until the start's first pass, the restart window of the owner's
    /// word of 2026-12-28, and out of the pool after it). A build before it skips the key and the journal row's
    /// trailing position 20, and counts every coin in the pool again (the rollback line).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collateral_rates: Vec<(Symbol, f64)>,
}

/// [`EngineSnapshotAccount::paid_at_balance_sync`]'s absence test: the bits of `0.0` (a `-0.0` is written, as the
/// journal's row writes it).
fn f64_is_zero(n: &f64) -> bool {
    n.to_bits() == 0
}

/// [`EngineSnapshot::venue`]'s and [`EngineSnapshotAccount::venue`]'s read: a venue's word, and the EMPTY word as
/// `Venue::User` (`crate::account::snapshot_venue`: the no-account placeholder a journal written before the engine's
/// venue was typed may hold); any other word refuses the snapshot, naming it. A typed segment (format 39) never holds the empty word: its
/// writer came after the engine's venue was typed.
fn snapshot_venue_word<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<vike_model::Venue, D::Error> {
    let word = String::deserialize(deserializer)?;
    crate::account::snapshot_venue(&word).map_err(serde::de::Error::custom)
}

/// One row of [`EngineSnapshotAccount::positions`]: `((venue, symbol, side), entry)`.
type PositionRow = ((vike_model::Venue, Symbol, PositionSide), PositionEntry);

/// [`EngineSnapshotAccount::positions`]' read: each row's venue word as [`snapshot_venue_word`] reads one (the EMPTY
/// word `Venue::User`); any other word refuses the snapshot, naming it.
fn position_rows<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<PositionRow>, D::Error> {
    let rows = Vec::<((String, Symbol, PositionSide), PositionEntry)>::deserialize(deserializer)?;
    rows.into_iter()
        .map(|((word, symbol, side), entry)| {
            Ok(((crate::account::snapshot_venue(&word)?, symbol, side), entry))
        })
        .collect::<Result<_, String>>()
        .map_err(serde::de::Error::custom)
}

/// One row of [`EngineSnapshotAccount::marks`]: `((venue, symbol), mark)`.
type MarkRow = ((vike_model::Venue, Symbol), f64);

/// [`EngineSnapshotAccount::marks`]' read: each row's venue word as [`snapshot_venue_word`] reads one (the EMPTY word
/// `Venue::User`); any other word refuses the snapshot, naming it.
fn mark_rows<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<MarkRow>, D::Error> {
    let rows = Vec::<((String, Symbol), f64)>::deserialize(deserializer)?;
    rows.into_iter()
        .map(|((word, symbol), px)| Ok(((crate::account::snapshot_venue(&word)?, symbol), px)))
        .collect::<Result<_, String>>()
        .map_err(serde::de::Error::custom)
}

/// [`EngineSnapshotAccount::commissions_by_asset`]'s and [`EngineSnapshotAccount::balances_by_asset`]'s read: every row whose
/// word an `Asset` holds.
fn asset_rows<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(vike_model::Asset, f64)>, D::Error> {
    let rows = Vec::<(String, f64)>::deserialize(deserializer)?;
    Ok(rows
        .into_iter()
        .filter_map(|(word, commission)| Some((vike_model::Asset::from_word(&word)?, commission)))
        .collect())
}

/// What [`EngineSnapshotAccount::coin`] persists: the money of a ledger kept in an inverse contract's settle coin,
/// and the mounted contract whose price values it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineSnapshotCoin {
    /// The mounted inverse contract (`crate::Account::set_coin_books`).
    pub symbol: Symbol,
    pub balance_mode: BalanceMode,
    pub balance: f64,
    pub realized_pnl: f64,
    pub closed_pnls: Vec<f64>,
    pub funding_paid: f64,
    pub commissions_paid: f64,
    /// The last journaled fill price of the contract (0.0 = none yet): what the reconcile floor is converted at
    /// (`crate::Account::coin_tolerance`).
    #[serde(default)]
    pub last_price: f64,
}

/// What [`EngineSnapshotAccount::fx`] persists: the foreign-quoted symbols and the rate per currency.
/// Lists, not maps (the DTO convention: insertion order is state and is hashed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineSnapshotFx {
    /// The currency every rate below is expressed in: the engine's `quote_asset` at the admission
    /// that first needed a rate. Stored so the table is self-describing and so the commission rule can tell
    /// a commission in the account's currency from a commission in a third one.
    pub account_currency: vike_model::Asset,
    /// `(symbol, quote currency)` of every foreign-quoted symbol, in admission order. The symbol's
    /// BASE contract value is in [`EngineSnapshotAccount::mult`] / [`EngineSnapshotAccount::inverse`].
    pub symbols: Vec<(Symbol, vike_model::Asset)>,
    /// One row per quote currency a symbol above is quoted in.
    pub rates: Vec<EngineSnapshotFxRate>,
}

/// One currency's standing rate: account-currency units per ONE unit of `currency`, and when it was
/// observed (the node's clock, journaled with the admission that carried it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineSnapshotFxRate {
    pub currency: vike_model::Asset,
    pub rate: f64,
    pub as_of_ms: i64,
    /// A rate refused for moving more than one step at once, remembered so that the SAME rate offered
    /// again, stamped later ([`Self::pending_as_of_ms`]), is accepted (a real jump) and a lone flipped
    /// one is not. Absent while there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<f64>,
    /// The stamp of the offer [`Self::pending`] remembers: what a confirming offer must be later than
    /// (`MIN_QUOTE_RATE_CONFIRM_GAP_MS`), and what the memory's expiry is measured from. Absent with
    /// `pending`; a `pending` without it (a snapshot written before it existed) restores as no memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_as_of_ms: Option<i64>,
}

/// Its serde is the derive's (`remote = "Self"`: the impls below call it), but for an older record's route-key WORD,
/// read into [`Self::route_key`] and [`Self::stand_in`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct EngineSnapshot {
    /// The engine's venue, written as its word (the bytes the `String` wrote, so [`state_hash`] does not move) and
    /// read by [`snapshot_venue_word`].
    #[serde(deserialize_with = "snapshot_venue_word")]
    pub venue: vike_model::Venue,
    pub symbol: Symbol,
    /// The engine's [`crate::Engine::quote_asset`], written as its word.
    pub quote_asset: vike_model::Asset,
    pub reduce_only_on_close: bool,
    pub extra_symbols: Vec<Symbol>,
    pub trading_state: TradingState,
    pub limits: RiskLimits,
    pub gate_order_times: Vec<i64>,
    /// insertion order preserved — the registry's reversed-scan semantics depend on it. A journal `Snapshot` of a
    /// booted engine leads with the ended chain records its core handed back (`crate::Engine::journal_snapshot_unsorted`'s
    /// `ended`), the oldest of the chain's orders, so an engine rebuilt from it holds them first.
    pub registry: Vec<(vike_model::OrderClientId, OrderRecord)>,
    pub account: EngineSnapshotAccount,
    /// The ACCOUNT's fill-dedup ledger (`crate::Account::apply_fill`'s). Typed, each id written as its text (the
    /// journal's `T`, the hash's JSON: the bytes the `String` wrote); an empty id refuses the read, and none is held.
    /// SORTED by text where it is written ([`Self::sort_trade_ids`], the canonical form; HashSet iteration order is
    /// nondeterministic): the core hands it over in no order (`crate::Engine::journal_snapshot_unsorted`).
    pub seen_trade_ids: Vec<TradeId>,
    /// The order FSM's trade-id set, written as its DIFFERENCE from [`Self::seen_trade_ids`]
    /// (`crate::account::fill_window`; journal format 34, where the set was written whole): the ids it holds that
    /// the account's does not, or holds at another fold day (a wrap whose bare fill was refused, a
    /// reconcile-adopted fill), SORTED as [`Self::seen_trade_ids`] is. A restore rebuilds the set as the account's
    /// ids, less [`Self::account_only_trade_ids`], plus these. Absent while empty (in steady state every fill comes
    /// as a bare fill and its wrap, so the two sets hold the same ids).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fsm_only_trade_ids: Vec<TradeId>,
    /// The ids of [`Self::seen_trade_ids`] the FSM set does not hold (a bare fill whose wrap has not come, one
    /// for an order the engine does not hold), SORTED as [`Self::seen_trade_ids`] is. Absent while empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub account_only_trade_ids: Vec<TradeId>,
    /// The liquidation frames folded (`crate::Engine`'s liquidation dedup), SORTED as [`Self::seen_trade_ids`] is.
    pub seen_liquidation_ids: Vec<TradeId>,
    /// The engine's `closing_events_dropped_order_still_live` (`crate::CoreCounters`). The journal keeps
    /// the counter's older name: the key is part of every written snapshot and of [`state_hash`].
    pub dropped_terminal_on_live: u64,
    pub equity_seed: f64,
    pub collect_applied_fills: bool,
    pub now_ms: i64,
    /// The engine STANDS IN for [`Self::route_key`]'s account without being its book ([`crate::Engine::stand_in`]:
    /// a stopped primary a newer engine of its account replaced, the no-account placeholder). Journal format 40, a
    /// LAZY step (`vike_journal`'s `format.rs`): a build before it read the flag out of the route-key word
    /// ([`RETIRED_ROUTE_KEY_SUFFIX`]), and would take a stand-in for its account's book. Absent while `false`.
    /// Declared before [`Self::route_key`] so [`state_hash`]'s formatter knows it when it hashes the key's word
    /// ([`Self::route_word`]); the flag itself is not hashed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stand_in: bool,
    /// WHICH ACCOUNT's engine this is (journal v17): the engine's [`crate::Engine::route_key`] when it is NOT its
    /// venue's default account (a labelled account, `venue#LABEL`) or the engine is a [`Self::stand_in`], `None`
    /// when it is the venue's sole or default account's own book. Format 40 made it TYPED: a record before it holds
    /// the WORD, a stand-in's with [`RETIRED_ROUTE_KEY_SUFFIX`], read into this and [`Self::stand_in`] once, where the
    /// record is read ([`Self::read_route_word`]).
    ///
    /// Written only in the labelled (or stand-in) case so a single-account engine's canonical JSON — and with it
    /// [`state_hash`], which is compared across binary versions — is byte-identical to a v16 one
    /// (pinned by `tests::state_hash_of_a_default_limits_snapshot_is_pinned`). The cost of that
    /// encoding is that a v16 `Snapshot` reads back `None` for EVERY engine, labelled or not; a reader
    /// that matches snapshots to engines by route key (`vike_core::replay::restore_for_boot`) treats
    /// two snapshots of one venue that both read `None` as unmatchable rather than guessing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_key: Option<vike_model::accounts::account_keys::AccountRef>,
    /// The node TOLD this engine that its account currency is `"USDT"`, the very spelling the
    /// constructor guesses (`Engine::set_account_currency`). A symbol quoted in another currency
    /// is admitted only once the engine's currency is a statement and not that guess
    /// (`Engine::account_currency_known`, `account-currency-unset`), and a replay that starts from
    /// this `Snapshot` and folds a journaled foreign admission must take the verdict the live engine
    /// took. Every other told currency is already visible as a `quote_asset` that is not the guess,
    /// so only this one case needs a field.
    ///
    /// Written only when `true`, so every engine that was never told, or told any currency but
    /// `"USDT"` (every FX account), keeps the canonical JSON, and with it the [`state_hash`], it
    /// always had.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_currency_set: bool,
    /// WHOSE BOOK this is: the tier the engine ran at (`paper`/`demo`/`live`), so a boot restore can
    /// refuse to put a `demo` account's positions into the `live` engine that took over its route key
    /// (the Binance lane twin `binance#PERP` has the same key at both tiers) or a `paper` book into a
    /// `demo` one. `None` = UNKNOWN: a snapshot written before this field, or by an engine nobody told
    /// its tier ([`crate::Engine::set_tier`]; `new` and `from_snapshot` of a tier-less
    /// snapshot seed `Paper`, which is not proof), and a reader treats unknown as it always did,
    /// restores it (`vike_core`'s `apply_restored_engines`); the next snapshot of an engine that was
    /// told carries the tier.
    ///
    /// Skipped while `None`, so an engine that was never told keeps its canonical JSON byte for byte.
    /// ⚠ NOT hashed ([`state_hash`] clears it, like [`Self::now_ms`]): it is assembly configuration,
    /// not folded state, and a hash that covered it would make a build that predates the field (a
    /// rollback) disagree with the hash this one recorded for every `demo`/`live` engine. No journal
    /// format step either (`vike_journal`'s `format.rs`): a build that predates the field ignores the
    /// key and restores tier-blind, as it always did, so there is no new way to misread the journal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<vike_model::AccountTier>,
    /// A PAPER engine's funding clocks ([`FundingClock`], one per perpetual it was told a funding rate
    /// for): the settlement its venue announced next, the rate in force and the last settlement this
    /// engine booked. Carried so a restart between two funding ticks still books the settlement it
    /// passed on the restored position, and never books one twice. Empty, and so absent from the bytes,
    /// on every engine that is not paper. ⚠ NOT hashed ([`state_hash`] clears it): the non-journaled
    /// funding-rate lane moves it, so a refold cannot re-derive it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub funding_clocks: Vec<FundingClock>,
    /// The account's backend holds a TIME release itself (`crate::Engine::set_native_time_release`,
    /// decision 0267's 2.6: IBKR's socket and not its Client Portal), so the core's accept sends such an
    /// order with its release. Carried so a replay core rebuilt from a `Snapshot` decides as the live engine
    /// did. Absent while `false` (every engine today, byte for byte). ⚠ NOT hashed ([`state_hash`] clears
    /// it): assembly configuration, as [`Self::tier`] is; a build from before the field ignores the key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native_time_release: bool,
    /// The engine's ACCOUNT CODE ([`crate::Engine::account_code`], decision 0270), so a replay core
    /// rebuilt from a `Snapshot` mints the order client ids the live engine minted. Absent while it is
    /// `OrderClientIdAccountCode::NONE` (every engine nobody told a code, byte for byte). ⚠ NOT hashed ([`state_hash`]
    /// clears it): assembly configuration, as [`Self::tier`] is; a build from before the field ignores the
    /// key (it stamps no account code), so no journal format step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_code: Option<vike_model::orders::client_id::OrderClientIdAccountCode>,
    /// The length of the venue's broker code ([`crate::Engine::broker_code_len`]), the other input of
    /// the engine's fitted id shape. Absent while `0`; carried and NOT hashed like [`Self::account_code`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broker_code_len: Option<u8>,
    /// The engine DAY each [`Self::seen_trade_ids`] entry was folded on, index for index: what a bounded
    /// snapshot (`crate::Engine::journal_snapshot`, the journal `Snapshot`'s form) windows the ledger by
    /// (`crate::account::fill_window`). Absent while the ledger is empty; a snapshot written before it restores
    /// every id at its own day. ⚠ NOT hashed ([`state_hash`] clears it): the ids are the fenced state, their
    /// days the window's bookkeeping. No journal format step on its own (a build from before ignores it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen_trade_days: Vec<u32>,
    /// [`Self::seen_trade_days`] for [`Self::fsm_only_trade_ids`]. ⚠ NOT hashed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fsm_only_trade_days: Vec<u32>,
    /// How many days of fold the bounded snapshot kept of the two trade-id sets (`crate::Engine::size_fill_window`,
    /// the node's reconcile read-back plus a margin), so a replay core rebuilt from it keeps what the live engine
    /// kept. Absent while it is [`crate::account::fill_window::WIDEST_WINDOW_DAYS`] (an engine nobody sized). ⚠ NOT
    /// hashed: configuration, as [`Self::tier`] is; a boot restore keeps the mount's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_window_days: Option<u32>,
    /// The fill ledger's FLOOR, epoch ms: set once a bounded snapshot LEFT AN ID OUT of
    /// [`Self::seen_trade_ids`] (or the ledger was restored with one), and then a fill stamped before it is
    /// refused (`crate::Account::apply_fill_on_day`) and not raised by the reconcile pass. Absent otherwise.
    /// ⚠ NOT hashed. This one IS a journal format step, stamped lazily (`vike_journal`'s `format.rs`,
    /// `snap_version_needed`): a build from before it would read the windowed list as the whole ledger and fold
    /// a re-delivery of a dropped id a second time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_floor_ms: Option<i64>,
    /// How many ENDED orders of the registry a bounded snapshot left out (`Engine::journal_snapshot`),
    /// counting those its source snapshot had left out already: `registry.len()` plus this is the count the
    /// engine's registry held, the figure an incident bundle reports. Absent while `0`. ⚠ NOT hashed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ended_orders_left_out: u64,
    /// The fresh-mint members of the engine's OPEN modify chains, `(member, root)`, each a key, written as its text
    /// and read in the table the snapshot is read in, the rows sorted by the member's text
    /// (`crate::execution_engine::OrderChainMembers`): a replacement past its shape's cap, or a member of a
    /// v1 chain, whose root no generation of its key names. A trimmed registry leaves an ended one out and a boot
    /// restore rebuilds no registry, so without these a cancel naming one could not reach its chain's live order.
    /// Absent while empty (every chain within its cap), so such an engine writes the bytes it did. ⚠ NOT hashed, as
    /// `OrderRecord::replaces`, which it is read off, is not. A journal format step, stamped lazily
    /// (`vike_journal`'s `format.rs`, `snap_version_needed`): a build from before it would skip the rows and send a
    /// cancel by such a member nowhere.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chain_members:
        Vec<(vike_model::orders::client_id::OrderIdKey, vike_model::orders::client_id::OrderIdKey)>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Serialize for EngineSnapshot {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        EngineSnapshot::serialize(self, s)
    }
}

/// The derive's read, but for `route_key`, taken first as text: a record before format 40 holds the WORD
/// ([`EngineSnapshot::read_route_word`]), a stand-in's with [`RETIRED_ROUTE_KEY_SUFFIX`]; a later one an account key's
/// word, which reads the same. Only a named or JSON payload (formats 31..=38) comes through here; a typed one is
/// `vike_journal`'s row.
impl<'de> Deserialize<'de> for EngineSnapshot {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Read {
            #[serde(flatten, deserialize_with = "EngineSnapshot::deserialize")]
            snap: EngineSnapshot,
            #[serde(default)]
            route_key: Option<String>,
        }
        let Read { mut snap, route_key } = Read::deserialize(d)?;
        if let Some(word) = route_key {
            let (key, stand_in) = EngineSnapshot::read_route_word(snap.venue, &word)
                .map_err(serde::de::Error::custom)?;
            snap.route_key = Some(key);
            snap.stand_in |= stand_in;
        }
        Ok(snap)
    }
}

/// One perpetual's FUNDING CLOCK on a paper engine (`Engine::note_funding_rate`): what the
/// venue's public funding feed said last, and what this engine has booked. The settlement at `next_timestamp`
/// is DUE once it is past `settled_timestamp` and either the core's clock reached it
/// (`Engine::settle_due_funding`, on a timer armed at it) or the venue announced a later one
/// (it rolled), at the last `rate` (and `price`) the venue stated before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FundingClock {
    /// The series symbol (the key the engine's position is folded under), interned: serialized as its text.
    pub symbol: vike_marketdata::Symbol,
    /// The settlement time the venue announced next, epoch-ms.
    pub next_timestamp: i64,
    /// The rate the venue stated for that settlement, per its funding interval.
    pub rate: f64,
    /// The price the venue charges funding on when it is not the mark (Hyperliquid's oracle price),
    /// as last stated; `None` is the mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    /// The newest settlement this engine has booked (or passed flat), epoch-ms; `0` for none. A
    /// journaled funding event folded on the engine advances it too, so a refold that books a
    /// settlement leaves the clock saying so.
    pub settled_timestamp: i64,
    /// Whether this process armed the core's timer at `next_timestamp` (in-process only: a restored clock
    /// reads `false`, so the first observation after a restart arms it again).
    #[serde(skip)]
    pub armed: bool,
}

impl EngineSnapshot {
    /// **The one reading of this snapshot's ACCOUNT**: the account key ([`Self::route_key`], none being
    /// [`Self::venue`]'s default account) and whether the engine was a STAND-IN ([`Self::stand_in`]).
    /// `crate::Engine::from_snapshot` reads it, and so does every reader that matches a journaled engine to an
    /// account (`vike_core`'s boot restore and refold, `vike-tradehub`'s boot re-admission). A key is read alone,
    /// so a snapshot of ANOTHER venue under a key still names that key's engine (the boot restore refuses it there,
    /// keeping its trading state).
    pub fn account(&self) -> (vike_model::accounts::account_keys::AccountRef, bool) {
        use vike_model::accounts::account_keys::AccountRef;
        (self.route_key.unwrap_or(AccountRef::sole_account_of(self.venue)), self.stand_in)
    }

    /// **The route-key WORD a record before journal format 40 holds, read into [`Self::route_key`] and
    /// [`Self::stand_in`]**: an account key's word is that account; a word ending in [`RETIRED_ROUTE_KEY_SUFFIX`] is a
    /// stand-in of the account before it, and of `venue`'s default account when that names none (the no-account
    /// placeholder's [`NO_ACCOUNT_WORD`]: no lookup reaches a stand-in, so its key only says which book it is beside).
    /// A stand-in always carries its key, so [`Self::route_word`] gives the word back.
    ///
    /// # Errors
    /// A word that is no account key (`vike_model::accounts::account_keys::AccountRef::from_word`) and no stand-in's,
    /// named in the sentence: the record that holds it is refused.
    pub fn read_route_word(
        venue: vike_model::Venue,
        word: &str,
    ) -> Result<(vike_model::accounts::account_keys::AccountRef, bool), String> {
        use vike_model::accounts::account_keys::AccountRef;
        match word.strip_suffix(RETIRED_ROUTE_KEY_SUFFIX) {
            Some(account) => Ok((
                AccountRef::from_word(account).unwrap_or(AccountRef::sole_account_of(venue)),
                true,
            )),
            None => AccountRef::from_word(word).map(|key| (key, false)).map_err(|e| e.to_string()),
        }
    }

    /// **The route-key WORD this engine was journaled under before format 40**, what [`state_hash`] hashes
    /// [`Self::route_key`] as (so the hash a build before it recorded still fences) and what a note names it by: the
    /// key's word, then [`RETIRED_ROUTE_KEY_SUFFIX`] for a [`Self::stand_in`], whose key on `Venue::User` (the
    /// no-account placeholder's, the one engine on no venue) is [`NO_ACCOUNT_WORD`]. `None` while there is no key.
    pub fn route_word(&self) -> Option<String> {
        let key = self.route_key?;
        if !self.stand_in {
            return Some(key.word());
        }
        let account = if key
            == vike_model::accounts::account_keys::AccountRef::sole_account_of(
                vike_model::Venue::User,
            ) {
            NO_ACCOUNT_WORD.to_owned()
        } else {
            key.word()
        };
        Some(format!("{account}{RETIRED_ROUTE_KEY_SUFFIX}"))
    }

    /// **The canonical order of the four trade-id lists**: each sorted by its ids' TEXT through the order table in
    /// scope (`TradeId`'s `Ord`), a fold day moved with its id. What [`state_hash`] and the journal's bytes read: the
    /// core hands a `Snapshot` over with the lists in no order (`crate::Engine::journal_snapshot_unsorted`), and the
    /// journal's write thread calls this before it hashes and encodes (`vike_journal`'s `append_snap_deferred`).
    /// Text and not numbers: a paper id's key names its session's row of the table, and the row is another in
    /// another table, so number order is no order across a restart (the bytes and the hash would move).
    pub fn sort_trade_ids(&mut self) {
        sort_by_text(&mut self.seen_trade_ids, &mut self.seen_trade_days);
        sort_by_text(&mut self.fsm_only_trade_ids, &mut self.fsm_only_trade_days);
        sort_by_text(&mut self.account_only_trade_ids, &mut Vec::new());
        sort_by_text(&mut self.seen_liquidation_ids, &mut Vec::new());
    }
}

/// `ids` in their texts' order through the order table in scope, each id's text written ONCE (a comparison of two
/// paper ids by `Ord` writes both), and `days`, when it holds a day per id, moved with them.
fn sort_by_text(ids: &mut Vec<TradeId>, days: &mut Vec<u32>) {
    let order: Vec<usize> = {
        let texts: Vec<_> = ids.iter().map(TradeId::text).collect();
        let mut order: Vec<usize> = (0..texts.len()).collect();
        order.sort_unstable_by(|&a, &b| texts[a].as_str().cmp(texts[b].as_str()));
        order
    };
    if days.len() == ids.len() {
        *days = order.iter().map(|&i| days[i]).collect();
    }
    let mut taken: Vec<Option<TradeId>> = std::mem::take(ids).into_iter().map(Some).collect();
    *ids = order.iter().filter_map(|&i| taken[i].take()).collect();
}

/// FNV-1a64 over the canonical JSON bytes (`vike_utility::fnv::fnv1a64`, a frozen algorithm);
/// NOT DefaultHasher (random seed).
///
/// **Two fields are EXCLUDED from the hash** — the top-level [`EngineSnapshot::now_ms`] and the
/// [`EngineSnapshotAccount::marks`] map — because NON-journaled market-data messages mutate both: the
/// runtime's dispatch stamps `engine.now_ms` for EVERY ingest message (before the exec-lane
/// journaling gate), and mark ticks update `account.marks`. Re-folding only the journaled exec lane
/// cannot re-derive them, so hashing them would fail the fence on a valid journal; the fence
/// verifies the RECOVERABLE order/account state. Each order's `created_ms` (set from `now_ms` at a
/// JOURNALED submit) stays hashed and IS reproducible: `JournalReplayQueueClock` replays the recorded
/// per-message `now_ms`.
///
/// **A third is excluded for the same reason: each registry order's `OrderRequest::data_delay`**
/// (decision 0140). The live core stamps it at submit from the delay labels its feeds report on the
/// NON-journaled `Ingest::DataDelay` lane, so a re-fold of the journaled exec lane submits the same
/// order UNLABELLED; hashing the label would fail the fence on a valid journal of a box trading off
/// delayed data. The label stays in the snapshot (a restore keeps it), exactly like the two above.
///
/// **A fourth is excluded because it is only a promise, not state: each registry order's
/// `OrderRecord::deferred_events`** (W19g), the fills and terminals an `Initialized` order holds for the
/// answer to its lost `OrderSubmitted`. The order's STATUS and fills are hashed as they land; the buffer is
/// not, so an order that took the ordinary road (it never replays them) hashes as it did before the
/// buffer existed, and an older build's recorded hash still fences. It stays in the snapshot, so a refold
/// that starts from a `Snapshot` taken while an order holds one replays it as the live run did.
///
/// **A fifth is excluded because it is configuration, not state: [`EngineSnapshot::tier`].** What the
/// engine's tier is does not move any folded number, and a hash that covered it would disagree with
/// the one a build that predates the field recomputes for the same journal (the rollback), for every
/// `demo` and `live` engine. A restore compares it directly instead (`apply_restored_engines`). So are
/// [`EngineSnapshot::native_time_release`] (the backend's fact), [`EngineSnapshot::account_code`] and
/// [`EngineSnapshot::broker_code_len`] (the inputs of the engine's id shape), configuration of the same kind.
///
/// **A sixth is excluded because a replay of an older journal does not make it: each registry order's
/// `OrderRecord::replaces`**, the lineage of a cancel-then-new modify. The core's modify driver writes it
/// when it places the replacement, and a replay places a cancel-first one at the replacement's journaled
/// mint, which names the order it replaces (`vike_journal`'s `MintedSubmit::replaces`); a journal written
/// before that key leaves the replay without the lineage. It is absent from every order never replaced, so
/// an older build's recorded hash still fences. So are the rows read off it, [`EngineSnapshot::chain_members`].
///
/// **A seventh is excluded for an older build's sake: each registry order's
/// `OrderRecord::lifetime_unknown`.** It says what the core does not know about an adopted order, it moves
/// no folded number, and a hash that covered it would disagree with the one a build that predates the field
/// recomputes for the same journal (the rollback).
///
/// **An eighth is excluded because market data moves it: [`EngineSnapshot::funding_clocks`].** The
/// non-journaled funding-rate lane writes the next settlement and its rate; the funding a paper engine
/// books from them is journaled as an ordinary funding event, which is what the fence covers.
///
/// **A ninth is excluded because it is the fill window's bookkeeping, not state: the fold days and the
/// floor of the two trade-id sets ([`EngineSnapshot::seen_trade_days`], [`EngineSnapshot::fsm_only_trade_days`],
/// [`EngineSnapshot::fill_floor_ms`]), the window's size ([`EngineSnapshot::fill_window_days`], configuration) and
/// the count of ended orders a bounded snapshot left out ([`EngineSnapshot::ended_orders_left_out`]).** The ids
/// (the FSM's as its difference from the account's) and the orders themselves stay hashed; what a bounded snapshot
/// keeps of them is a function of folded state and the window it carries (the newest id's day, the newest order's
/// `created_ms`), so a replay keeps what the live run kept.
///
/// **And one field is hashed as what a build before journal format 40 wrote for it: [`EngineSnapshot::route_key`] of
/// a [`EngineSnapshot::stand_in`]**, as its word ([`EngineSnapshot::route_word`]: the account's word and
/// [`RETIRED_ROUTE_KEY_SUFFIX`], `no-account#stopped` for the placeholder), the flag itself not at all. So the hash a
/// build before it recorded for a `Snapshot` holding a stand-in still fences its replay, and the step moved no hash.
///
/// **Journal format 50 moved every hash** (a trade's charge named «commission», the owner's rule of 2026-12-23): the
/// keys of [`COMMISSION_KEYS_BEFORE_FORMAT_50`] are hashed in their new words, which every engine writes. The hash a
/// build before it recorded is [`state_hash_before_commission_names`], what the replay of such a journal fences on.
///
/// All of them REMAIN in the snapshot structs (restore needs them). The hash is that of the canonical
/// JSON with each of them cleared (`state_hash_by_clone`, the spec), taken in ONE serialization with
/// no clone ([`StateHashFormatter`], whose `hashed_as` table spells the exclusions); a live core's cadence
/// `Snapshot` takes it on the journal's write thread (`vike_journal`'s `append_snap_deferred`). The stored hashes and the replay
/// recomputation both get THIS value; debug builds check every one against the spec.
pub fn state_hash(engines: &[EngineSnapshot]) -> u64 {
    let hash = streamed_hash(engines, StateHashFormatter::for_slice());
    debug_assert_eq!(hash, state_hash_by_clone(engines), "the streaming state hash left its spec");
    hash
}

/// The digest `hasher` takes of `engines` in one serialization.
fn streamed_hash(engines: &[EngineSnapshot], mut hasher: StateHashFormatter) -> u64 {
    serde::Serialize::serialize(
        engines,
        &mut serde_json::Serializer::with_formatter(std::io::sink(), &mut hasher),
    )
    .expect("EngineSnapshot serializes");
    hasher.finish().expect("a slice serializes as one array")
}

/// The keys of an engine snapshot journal format 50 renamed for a trade's charge, each as `(the word a build before
/// it wrote, the word this build writes)`: the account's three, a coin ledger's `commissions_paid` and a mount
/// attribution's (`vike_journal`'s) by the same word. The one place the old words live: what
/// [`state_hash_before_commission_names`] hashes, and what `vike_journal` reads a named payload (formats 31..=38) by.
pub const COMMISSION_KEYS_BEFORE_FORMAT_50: [(&str, &str); 3] = [
    ("fees_paid", "commissions_paid"),
    ("fees_by_asset", "commissions_by_asset"),
    ("fee_adjusted", "commission_corrected"),
];

/// [`state_hash`] as a build before journal format 50 took it: the same canonical JSON with each key of
/// [`COMMISSION_KEYS_BEFORE_FORMAT_50`] in its old word. What every `Snapshot` a v42..=49 build wrote recorded, so the
/// replay of such a journal still fences (`vike_core::replay::replay_offline`); nothing writes it. Taken as
/// [`state_hash`] is, in one serialization ([`StateHashFormatter::for_slice_before_commission_names`]); debug builds
/// check it against the spec, the canonical JSON with the keys put back in their old words.
pub fn state_hash_before_commission_names(engines: &[EngineSnapshot]) -> u64 {
    let hash = streamed_hash(engines, StateHashFormatter::for_slice_before_commission_names());
    debug_assert_eq!(
        hash,
        state_hash_before_commission_names_by_clone(engines),
        "the streaming state hash in the old words left its spec"
    );
    hash
}

/// The spec of [`state_hash_before_commission_names`]: the canonical JSON with each key of
/// [`COMMISSION_KEYS_BEFORE_FORMAT_50`] written back in its old word. An unescaped `"<word>":` is only ever a key (a
/// string value's quotes are escaped), and no map key of an engine is such a word.
fn state_hash_before_commission_names_by_clone(engines: &[EngineSnapshot]) -> u64 {
    let mut json = state_hash_json(engines);
    for (before, now) in COMMISSION_KEYS_BEFORE_FORMAT_50 {
        json = json.replace(&format!("\"{now}\":"), &format!("\"{before}\":"));
    }
    vike_utility::fnv::fnv1a64(json.as_bytes())
}

/// [`state_hash`] as it was first written: clone every engine, clear the non-reproducible fields, hash
/// the canonical JSON of the rest. The spec [`StateHashFormatter`] must equal; a new exclusion goes here
/// AND in its `hashed_as` table.
fn state_hash_by_clone(engines: &[EngineSnapshot]) -> u64 {
    vike_utility::fnv::fnv1a64(state_hash_json(engines).as_bytes())
}

/// The canonical JSON [`state_hash_by_clone`] hashes.
fn state_hash_json(engines: &[EngineSnapshot]) -> String {
    // Clone-and-clear the non-reproducible fields, then the canonical JSON of the rest.
    let mut hashable = engines.to_vec();
    for e in &mut hashable {
        e.seen_trade_days.clear();
        e.fsm_only_trade_days.clear();
        e.fill_window_days = None;
        e.fill_floor_ms = None;
        e.ended_orders_left_out = 0;
        e.chain_members.clear(); // the modify lineage, as `replaces` below
        e.tier = None;
        e.native_time_release = false; // configuration, as the tier is
        e.account_code = None; // …and so are the id shape's inputs
        e.broker_code_len = None;
        e.funding_clocks.clear();
        e.now_ms = 0;
        e.account.marks.clear();
        for (_, order) in &mut e.registry {
            order.request.data_delay = None;
            order.deferred_events.clear();
            // The modify lineage is state a restore reads from the `Snapshot`, not a fact the replay fence
            // compares (the doc above).
            order.replaces = None;
            order.lifetime_unknown = false;
        }
    }
    // a stand-in's key as its word (`EngineSnapshot::route_word`), the flag cleared: `[a,b]` is the compact JSON of
    // the slice, and the key's `"route_key":"<word>"` is the only one in an engine with no deferred events
    let mut json = String::from("[");
    for (i, e) in hashable.iter_mut().enumerate() {
        let word = e.route_word();
        let typed = std::mem::take(&mut e.stand_in).then(|| e.route_key.map(|k| k.word()));
        let mut one = serde_json::to_string(e).expect("EngineSnapshot serializes");
        if let (Some(Some(typed)), Some(word)) = (typed, word) {
            one = one.replacen(
                &format!("\"route_key\":\"{typed}\""),
                &format!("\"route_key\":\"{word}\""),
                1,
            );
        }
        if i > 0 {
            json.push(',');
        }
        json.push_str(&one);
    }
    json.push(']');
    json
}

#[cfg(test)]
mod tests;
