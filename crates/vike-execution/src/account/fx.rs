//! The multi-currency half of [`Account`]: a symbol quoted in a currency other than the account's
//! has its money booked in the ACCOUNT's currency through one factor per quote currency.
//!
//! # The model
//!
//! * **The ledger stays ONE currency**, the account's (`Engine::quote_asset`). A symbol
//!   quoted in another currency ("JPY" for USDJPY on a USD account) carries that currency, and each
//!   such currency has ONE standing RATE `r`: account-currency units per ONE unit of it (`1/150`,
//!   never `150`) and the instant it was observed.
//! * **The conversion lives inside the contract value.** [`Account::contract_value_of_key`] returns
//!   `ContractValue::in_account(r)` of the venue's own (BASE) unit, written into the same per-symbol
//!   grid the fold already reads. Every money product on the order path (the gate's notional and
//!   exposure caps, margin, both PnLs, the margin call, the mount ledgers, the published block)
//!   goes through that one lookup, so the fold stays one lookup returning one 16-byte `Copy` value
//!   and no consumer is edited. What this module owns is COLD: the BASE values, the quote
//!   currencies, the rates, and the rewrite that keeps the grid's rows equal to
//!   `base.in_account(rate)` whenever a rate moves (copy-on-write through the `Arc`, like
//!   [`Account::admit_contract_value`]).
//! * **Realized PnL converts ONCE, at the rate in force when the fill folds**: quote-currency PnL
//!   times the close-time rate. That is the margin-account convention; no entry rate is stored and
//!   `PositionEntry` is unchanged. Unrealized PnL moves with today's rate. A rate that moves
//!   between two fills never changes what the first one booked.
//! * **The rate is a journaled input**: it rides `Command::AdmitSymbol`
//!   (`SymbolAdmission::quote_rate`), so a replay prices every fill with the rate that preceded it
//!   and needs no venue. A rate is refreshed by admitting the symbol again.
//!
//! # Fail closed, never par
//!
//! * **One staleness window**, held by the book (`Account::set_quote_rate_ttl_ms`, [`DEFAULT_QUOTE_RATE_TTL_MS`]
//!   unless a history core sets another; every live and paper engine judges at the constant): every age
//!   verdict below reads it.
//! * No usable rate: the symbol is not admitted (`no-quote-rate`); a rate older than the window on
//!   arrival is refused too (`quote-rate-stale`), and so is one
//!   stamped more than [`QUOTE_RATE_FUTURE_SKEW_MS`] AHEAD of the engine's clock
//!   (`quote-rate-future`): a stamp from the future would pin the rate, because every real refresh
//!   is older than it and the newer-wins rule would keep it for ever.
//! * A rate that stands and then ages past the window denies OPENING orders on that currency's
//!   symbols (`quote-rate-stale`, the gate's lane); a covered reduce is never held up and the
//!   valuation keeps the last rate. A standing stamp that is ahead of the clock by more than the
//!   skew (the clock stepped back) is stale too. [`Account::quote_leg`] is the one answer both read.
//! * A rate that moves more than [`MAX_QUOTE_RATE_STEP`] in one update is refused
//!   (`quote-rate-jump`) and remembered WITH ITS STAMP: it is accepted as a real move only when the
//!   same rate is offered again, stamped at least [`MIN_QUOTE_RATE_CONFIRM_GAP_MS`] later, while the
//!   memory is no older than the window. Two offers with one stamp (a re-delivered
//!   command; two symbols of one currency in one refresh batch) are one observation and never
//!   confirm each other.
//! * **A currency is a [`vike_model::Asset`] in `vike_model::currency_code`'s spelling** (trimmed, upper case): the
//!   caller reads the word once (`vike_model::currency_asset`), and the book compares and keys the value as it
//!   stands, so `usd` and `USD` are one currency, never two rows of a rate book.
//! * A value is never built from a degenerate rate: `ContractValue::in_account` answers `None`
//!   rather than fold it to 1.0.
//! * **A commission, a funding amount or a forced-close fee converts by the currency it is STATED in.** In
//!   the account's currency (or, for a commission, in none) it books as stated; in the symbol's quote
//!   currency or in any THIRD currency the book holds a usable rate for (the rate of a quote
//!   currency in use, account-currency units per ONE unit, the same orientation as everywhere
//!   here), it books times that rate; a currency the book has no usable rate for is not booked at
//!   par, it is left out of the ledger, counted ([`Account::commissions_unconverted`]) and said (the
//!   venue's balance holds it, reconcile re-converges the rest). A funding amount or a forced-close
//!   commission on a foreign-quoted symbol whose event states NO currency (`FundingEvent::currency`,
//!   `PositionLiquidated::fee_currency`: every producer today) is left out the same way. The same rule
//!   holds on an ACCOUNT-QUOTED symbol of such a ledger: a currency other than the account's needs a
//!   rate there too, except the coin of an INVERSE contract (its commission and its funding book as the
//!   single-currency ledger always did, the coin at the fill price or the event's mark). A rate that was
//!   already STALE when the event happened (older than the window at the event's own `ts`, or an
//!   event that states none: it cannot show the rate was fresh) books at
//!   its last value and FLAGS ([`Account::commissions_at_stale_rate`], one WARN per decade): a commission is a
//!   venue fact and is never denied for the age of a rate; only an OPENING order on the rate's own
//!   symbols is.
//!
//! # What persists
//!
//! `EngineSnapshotAccount::mult` / `inverse` keep the BASE value of every symbol, and `EngineSnapshotAccount::fx`
//! (absent while the book is empty, so every existing engine hashes byte-for-byte as before) names
//! the foreign-quoted symbols and the rate of each currency. [`Account::restore`] rebuilds the
//! effective grid from them with the same function the admission used.

use std::sync::Arc;

use std::hash::BuildHasherDefault;

use indexmap::IndexMap;
use vike_marketdata::{Symbol, WordHash};
use vike_model::events::FillEvent;
use vike_model::{Asset, ContractValue};

use super::{
    Account, DEFAULT_QUOTE_RATE_TTL_MS, MAX_QUOTE_RATE_STEP, MIN_QUOTE_RATE_CONFIRM_GAP_MS,
    QUOTE_RATE_FUTURE_SKEW_MS,
};
use crate::execution_engine::AppliedFx;
use crate::{Interned, QuoteRateView};

mod restore;
pub(crate) mod series;

#[cfg(test)]
mod quote_rate_ttl_tests;

/// The rates this engine believes at all: no currency is worth less than a trillionth or more than
/// a trillion of another. It exists so the product `base · rate` of every symbol stays representable
/// (`ContractValue::in_account` re-checks), not as a sanity bound on markets.
const MIN_QUOTE_RATE: f64 = 1e-12;
const MAX_QUOTE_RATE: f64 = 1e12;

/// Two refused jumps within this relative distance are "the same rate sent again".
const RESEND_REL_TOLERANCE: f64 = 1e-3;

/// Whether the `n`th occurrence of a left-out amount is one worth a log line: the 1st, 10th, 100th,
/// ... So a standing fault is repeated (it does not go quiet after the first line) at a volume that
/// grows with the LOGARITHM of the count, and the engine reads no clock for it (the fold may not:
/// `crates/vike-ops/tests/architecture/clock_pin.rs`).
fn worth_saying(n: u64) -> bool {
    let mut p: u64 = 1;
    while p < n {
        match p.checked_mul(10) {
            Some(next) => p = next,
            None => return false,
        }
    }
    p == n
}

fn valid_rate(r: f64) -> bool {
    r.is_finite() && (MIN_QUOTE_RATE..=MAX_QUOTE_RATE).contains(&r)
}

/// Whether a rate observed at `as_of_ms` cannot be relied on at `now_ms`: older than the staleness
/// window `window_ms` (the engine's is [`DEFAULT_QUOTE_RATE_TTL_MS`]; a conversion series' is twice its
/// interval, `ConversionSeries::stale_at`), or stamped further ahead of the clock than the skew allows (a
/// stamp the clock has not reached is not a measurement of the present). `saturating_sub` on both sides: a
/// stamp of `i64::MAX` or `i64::MIN` is unreliable, not an overflow.
fn unreliable_at(as_of_ms: i64, now_ms: i64, window_ms: i64) -> bool {
    now_ms.saturating_sub(as_of_ms) > window_ms
        || as_of_ms.saturating_sub(now_ms) > QUOTE_RATE_FUTURE_SKEW_MS
}

/// The cold structures behind [`Account`]'s foreign-quoted symbols. Present (as `Some(Box)`) exactly
/// while at least one symbol is quoted in a currency other than the account's.
#[derive(Debug, Clone)]
pub(super) struct AccountLedgerFx {
    /// The currency every rate is expressed in: the engine's `quote_asset` when the first foreign
    /// symbol was admitted.
    pub(super) account_currency: Asset,
    /// [`Self::account_currency`]'s word, interned once so a publish copies it instead of interning it.
    account_name: Symbol,
    /// Foreign-quoted symbols, in admission order (their effective rows live in `Account::values`), keyed by the
    /// interned symbol (`WordHash`: its stored hash, no text read).
    pub(super) symbols: IndexMap<Symbol, FxSymbol, BuildHasherDefault<WordHash>>,
    /// One standing rate per quote currency in use, in first-use order.
    pub(super) rates: IndexMap<Asset, AccountLedgerFxRate>,
    /// The window past which a rate is stale, in the engine's clock ms, read by every staleness verdict below
    /// ([`Account::set_quote_rate_ttl_ms`]): [`DEFAULT_QUOTE_RATE_TTL_MS`] unless a history core sets another.
    /// Here, not on `Account`, because `Account` sits in the core's fenced hot struct and only an account with a
    /// foreign-quoted symbol reads it. Configuration: not snapshotted, so a book a restore rebuilds starts at the
    /// constant.
    quote_rate_ttl_ms: i64,
    /// Commissions, funding and forced-close fees left out because their currency cannot be converted.
    /// A live health signal like `Account::duplicate_fills_refused`: not snapshotted.
    unconverted: u64,
    /// Amounts booked at a rate that was already older than the staleness window when the event
    /// happened ([`AccountLedgerFx::note_rate_used`]). Same kind of signal as `unconverted`: not snapshotted,
    /// and never read by an amount.
    at_stale_rate: u64,
    /// `(what, key, times seen)`; a line is said on the 1st, 10th, 100th... time ([`worth_saying`]).
    /// Not snapshotted.
    said: Vec<(&'static str, String, u64)>,
}

#[derive(Debug, Clone)]
pub(super) struct FxSymbol {
    pub(super) currency: Asset,
    /// The venue's own unit, before any rate.
    pub(super) base: ContractValue,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AccountLedgerFxRate {
    /// The currency's code, interned once at admission so a publish copies it instead of
    /// allocating it (the published block is built per event on a sporadic feed).
    pub(super) name: Symbol,
    pub(super) rate: f64,
    pub(super) as_of_ms: i64,
    /// A rate refused as a jump, waiting to be offered again (see [`MAX_QUOTE_RATE_STEP`]).
    pub(super) pending: Option<AccountLedgerFxPendingRate>,
}

/// A refused jump and the stamp of the offer that carried it: what a CONFIRMING offer is compared
/// with. The stamp is what makes "offered twice" mean two observations.
#[derive(Debug, Clone, Copy)]
pub(super) struct AccountLedgerFxPendingRate {
    pub(super) rate: f64,
    pub(super) as_of_ms: i64,
}

impl AccountLedgerFxPendingRate {
    /// `offered` is this memory's rate again (inside the resend tolerance).
    fn same_rate(&self, offered: f64) -> bool {
        (offered - self.rate).abs() <= RESEND_REL_TOLERANCE * self.rate
    }

    /// The memory is older than the staleness window `ttl_ms` at `now_ms`: it confirms nothing any more.
    fn expired(&self, now_ms: i64, ttl_ms: i64) -> bool {
        now_ms.saturating_sub(self.as_of_ms) > ttl_ms
    }

    /// Whether an offer of `offered` stamped `as_of_ms` and judged at `now_ms` confirms this refused
    /// jump: the same rate, a LATER observation (at least the minimum gap after this one's stamp, so
    /// a re-delivered command or a second symbol of the same refresh batch can never confirm what
    /// its twin was refused for), and a memory that has not expired.
    fn confirmed_by(&self, offered: f64, as_of_ms: i64, now_ms: i64, ttl_ms: i64) -> bool {
        self.same_rate(offered)
            && as_of_ms.saturating_sub(self.as_of_ms) >= MIN_QUOTE_RATE_CONFIRM_GAP_MS
            && !self.expired(now_ms, ttl_ms)
    }
}

enum Offer {
    /// Take the offered rate.
    Set,
    /// The offer is older than the standing rate: keep the standing one.
    Keep,
    /// The offer moves the standing rate by more than one step and no earlier observation of it
    /// stands to confirm it.
    Jump,
}

impl AccountLedgerFxRate {
    fn judge(&self, offered: f64, as_of_ms: i64, now_ms: i64, ttl_ms: i64) -> Offer {
        if as_of_ms < self.as_of_ms {
            return Offer::Keep;
        }
        let step = if offered >= self.rate { offered / self.rate } else { self.rate / offered };
        if step <= MAX_QUOTE_RATE_STEP {
            return Offer::Set;
        }
        match self.pending {
            Some(p) if p.confirmed_by(offered, as_of_ms, now_ms, ttl_ms) => Offer::Set,
            _ => Offer::Jump,
        }
    }
}

impl AccountLedgerFx {
    fn new(account_ccy: Asset) -> Self {
        AccountLedgerFx {
            account_currency: account_ccy,
            account_name: Symbol::from(account_ccy.word()),
            symbols: IndexMap::default(),
            rates: IndexMap::new(),
            quote_rate_ttl_ms: DEFAULT_QUOTE_RATE_TTL_MS,
            unconverted: 0,
            at_stale_rate: 0,
            said: Vec::new(),
        }
    }

    /// The standing, usable rate row of `currency`: any quote currency in use, the symbol's own or a THIRD
    /// one a commission or a funding is stated in (reached only by an amount stated in a currency other than the
    /// account's). `None` when the book holds no row for it or the row's rate is not a usable number: fail
    /// closed, never 1.0.
    fn row_of(&self, currency: Asset) -> Option<AccountLedgerFxRate> {
        self.rates.get(&currency).filter(|c| valid_rate(c.rate)).copied()
    }

    /// [`Account::quote_rate_of`] past its one pointer test: out of every caller's line, so whether LLVM inlines the
    /// rate row's `IndexMap::get` here cannot move a caller's code. Inlined into the mount's status tell
    /// (`crates/vike-core/src/runtime/cold/hooks.rs`'s `tell_statuses`), it added a second bounds-check panic there,
    /// tail-merged with the symbol row's, and cost the tell's slot loop +3 instructions an iteration (F0 2026-12-27,
    /// `folio-core 1000 100 --idle` +23.5k a run).
    ///
    /// How often: once per quote-rate read on an account holding a foreign-quoted symbol; never on any other.
    #[cold]
    #[inline(never)]
    fn quote_rate_of(&self, symbol: Symbol) -> f64 {
        match self.symbols.get(&symbol) {
            None => 1.0,
            Some(s) => self.rates.get(&s.currency).map_or(f64::NAN, |c| c.rate),
        }
    }

    /// Flag an amount just booked at `row`'s rate when that rate was already older than the staleness
    /// window at `event_ms`, the event's OWN timestamp: counted, and said on the 1st, 10th, 100th...
    /// time for the currency. The amount itself is booked either way, at the last rate (a venue commission
    /// is a fact, and the age of a rate never denies one).
    ///
    /// Judged at the EVENT's time, not at a clock the engine hands the ledger: the event is
    /// journaled, so a replay judges exactly as the live run did, and the fold carries no extra call
    /// (a `note_fx_clock` call inside `Engine::on_event` moved the gated journal variants by
    /// 10 to 40 ns at p50 through the layout of that function alone). Only the side "the rate was old
    /// when it happened" is judged: a rate NEWER than the event (a replayed fill from history) is not
    /// stale. An event that states no time (`ts <= 0`) cannot show the rate was fresh, so it IS
    /// flagged; it is still booked, because refusing a venue commission would leave the balance short by an
    /// amount the venue charged and a flag costs nothing the commission does not. The timestamps of the
    /// venues that state a currency are milliseconds, the unit of `as_of_ms`.
    fn note_rate_used(&mut self, row: AccountLedgerFxRate, event_ms: i64, what: &'static str) {
        if event_ms > 0 && event_ms.saturating_sub(row.as_of_ms) <= self.quote_rate_ttl_ms {
            return;
        }
        self.at_stale_rate += 1;
        if let Some(times) = self.seen("stale rate", row.name.as_str()) {
            tracing::warn!(
                target: "vike_execution::account",
                what,
                currency = %row.name,
                as_of_ms = row.as_of_ms,
                event_ms,
                times,
                account_ccy = %self.account_currency,
                "BOOKED AT A STALE RATE: an amount was converted into the account's currency at the \
                 last rate this engine holds for its currency, which was already older than the \
                 staleness window when the event happened. It is booked, not denied; opening orders \
                 on that currency's symbols are denied until the node renews the rate."
            );
        }
    }

    /// The published rows ([`Account::quote_rate_table`]): not inlined, so the empty case stays a
    /// null test at the call site.
    #[inline(never)]
    fn table(&self, now_ms: i64) -> (Interned, Vec<QuoteRateView>) {
        let rows = self
            .rates
            .values()
            .map(|c| QuoteRateView {
                currency: Interned::from(c.name),
                rate: c.rate,
                as_of_ms: c.as_of_ms,
                stale: !valid_rate(c.rate)
                    || unreliable_at(c.as_of_ms, now_ms, self.quote_rate_ttl_ms),
                held: false,
            })
            .collect();
        (Interned::from(self.account_name), rows)
    }

    /// Count `(what, key)` seen once more and say whether this is a time worth a line.
    fn seen(&mut self, what: &'static str, key: &str) -> Option<u64> {
        let n = match self.said.iter_mut().find(|(w, k, _)| *w == what && k == key) {
            Some((_, _, n)) => {
                *n += 1;
                *n
            }
            None => {
                self.said.push((what, key.to_string(), 1));
                1
            }
        };
        worth_saying(n).then_some(n)
    }

    /// Count one amount left out of the ledger and say so on the 1st, 10th, 100th... time
    /// `(what, key)` is seen, with the count, so a standing fault is not a one-line event that goes
    /// quiet (`Account::commissions_unconverted` has no other reader).
    fn note_unconverted(&mut self, what: &'static str, key: &str) {
        self.unconverted += 1;
        if let Some(times) = self.seen(what, key) {
            tracing::warn!(
                target: "vike_execution::account",
                what,
                key,
                times,
                account_ccy = %self.account_currency,
                "NOT BOOKED: an amount whose currency this account cannot convert into its own \
                 (a commission, funding or forced-close fee stated in a currency this engine holds no rate \
                 for, or a funding / forced-close fee on a foreign-quoted symbol that states no \
                 currency). Booking it at par would be a guess; the venue's balance holds it and \
                 reconcile re-converges the rest."
            );
        }
    }
}

impl Account {
    /// Whether this account holds a symbol quoted in a currency other than its own. One `Option`
    /// check — the test every path outside the fold makes before it does anything about currencies.
    #[inline]
    pub fn has_foreign_quote(&self) -> bool {
        self.fx.is_some()
    }

    /// The currency the rates of this ledger's foreign-quoted symbols are expressed in; `None`
    /// while it holds no such symbol.
    pub fn fx_account_currency(&self) -> Option<Asset> {
        self.fx.as_ref().map(|f| f.account_currency)
    }

    /// Whether `symbol` is quoted in a currency other than the account's.
    pub fn is_foreign_quoted(&self, symbol: Symbol) -> bool {
        self.fx.as_ref().is_some_and(|f| f.symbols.contains_key(&symbol))
    }

    /// The currency `symbol` is quoted in, when it is not the account's.
    pub fn quote_currency_of(&self, symbol: Symbol) -> Option<Asset> {
        self.fx.as_ref()?.symbols.get(&symbol).map(|s| s.currency)
    }

    /// Account-currency units per one unit of `symbol`'s quote currency: `1.0` for a symbol quoted
    /// in the account's own currency (and for one the account does not know). `NaN` for a
    /// foreign-quoted symbol with no standing rate, which only a hand-edited snapshot can produce:
    /// never a number that would pass for par. The gate reads [`Self::quote_leg`], which carries the
    /// staleness verdict too.
    #[inline]
    pub fn quote_rate_of(&self, symbol: Symbol) -> f64 {
        let Some(fx) = &self.fx else { return 1.0 };
        fx.quote_rate_of(symbol)
    }

    /// `symbol`'s value in its OWN quote currency, before decision 0183's factor: [`Self::contract_value_of_key`]
    /// for a symbol quoted in the account's currency, the venue's unit for a foreign-quoted one. With
    /// [`Self::quote_rate_of`] it is what a caller that takes the factor as a parameter needs (the strategy
    /// broker's sizing law, `vike_model::ContractValue::unit_value`): a rated symbol's grid row is exactly
    /// this value `in_account` that rate, and an UNRATED one's (`NaN`) is refused there instead of valued at
    /// par. One `Option` test for an account without a foreign-quoted symbol; the grid and the fx book are
    /// read by handle.
    #[inline]
    pub fn base_value_of_key(&self, symbol: Symbol) -> ContractValue {
        self.base_value(symbol, self.contract_value_of_key(symbol))
    }

    /// Set the window past which a quote-currency rate is stale ([`DEFAULT_QUOTE_RATE_TTL_MS`] until set), the one
    /// every staleness verdict of the fx book reads: the gate's leg and the published table, the arrival refusal
    /// `quote-rate-stale`, the jump memory's life, the flag on an amount booked at a stale rate, the next flip of the
    /// table and the age a restore gives a future stamp. ⚠ Only a history core calls it (it writes no journal, so no
    /// replay has to reproduce its window); a live or paper engine never does, so its every verdict is the constant's.
    ///
    /// The window lives in the cold fx book, so it is set once the account quotes a symbol in a foreign currency
    /// (declared or admitted), and it goes with the book when the last such symbol is released. Cold: once at assembly.
    /// A book born later (the first `declare_quoted` or `admit_quoted` after `release_quoted` emptied it, or on an
    /// account with none yet) starts at [`DEFAULT_QUOTE_RATE_TTL_MS`]: a history core declares every converted symbol
    /// FIRST, then sets the window, and treats the `Err` as the run's refusal.
    ///
    /// # Errors
    /// `no-foreign-quote`: the account quotes nothing in a foreign currency yet; nothing is set.
    pub fn set_quote_rate_ttl_ms(&mut self, ms: i64) -> Result<(), &'static str> {
        // not-a-refusal: only a history core's assembly calls this, after it declared the symbol; a bug, no input
        let Some(fx) = self.fx.as_mut() else { return Err("no-foreign-quote") };
        fx.quote_rate_ttl_ms = ms;
        Ok(())
    }

    /// The pre-trade gate's view of `symbol`'s quote currency: `(rate, stale)`. `(1.0, false)` for a
    /// symbol quoted in the account's currency; for a foreign one the standing rate and whether it is
    /// older than the account's window ([`Self::set_quote_rate_ttl_ms`]) at `now_ms` (the engine's clock, which a replay
    /// reproduces) or stamped further ahead of that clock than [`QUOTE_RATE_FUTURE_SKEW_MS`] (the
    /// clock stepped back: a stamp the clock has not reached is not a fresh rate). A foreign symbol
    /// with no standing rate (a hand-edited snapshot only) is `(1.0, true)`, and one whose rate is
    /// not a usable number is `(that rate, true)`: stale for ever, so an opening order is denied
    /// rather than valued at par.
    #[inline]
    pub fn quote_leg(&self, symbol: Symbol, now_ms: i64) -> (f64, bool) {
        let Some(fx) = &self.fx else { return (1.0, false) };
        let Some(symbol_name) = fx.symbols.get(&symbol) else { return (1.0, false) };
        // by index, never `IndexMap::get`: whether `get` inlined into the gate's two reads moved with code far from
        // it and re-laid out `Engine::gate_judgement`'s hot path (F0 2026-12-09: +4 instructions an order, twice)
        let row = fx.rates.get_index_of(&symbol_name.currency).and_then(|i| fx.rates.get_index(i));
        match row.map(|(_, c)| c) {
            // A rate row that is not a usable number (a hand-edited snapshot only) is stale for
            // ever, whatever its age: the same verdict as a missing row.
            Some(c) => (
                c.rate,
                !valid_rate(c.rate) || unreliable_at(c.as_of_ms, now_ms, fx.quote_rate_ttl_ms),
            ),
            None => (1.0, true),
        }
    }

    /// The published rate table: the currency the rates are expressed in and one row per quote
    /// currency, each with its age verdict at `now_ms`. `("", [])` — no allocation — for an account
    /// with no foreign-quoted symbol. Cold per publish, behind the same `Option` check.
    ///
    /// A STALE row also says whether a position is open in a symbol quoted in its currency
    /// ([`QuoteRateView::held`]); a fresh row is never looked at, so a publish with every rate fresh
    /// does what it did before the flag existed.
    #[inline]
    pub fn quote_rate_table(&self, now_ms: i64) -> (Interned, Vec<QuoteRateView>) {
        match &self.fx {
            None => (Interned::default(), Vec::new()),
            Some(fx) => {
                let (currency, mut rows) = fx.table(now_ms);
                // `table` writes one row per rate, in the book's order.
                for (row, quoted) in rows.iter_mut().zip(fx.rates.keys()).filter(|(r, _)| r.stale) {
                    row.held = self.holds_quoted_in(fx, *quoted);
                }
                (currency, rows)
            }
        }
    }

    /// The first instant after `now_ms` at which a row of [`Self::quote_rate_table`] changes its verdict on the clock
    /// alone: a fresh rate goes stale past the staleness window, a rate stamped ahead of the clock comes inside the
    /// skew; `None` when no row will (no foreign-quoted symbol, every rate stale by age or not a usable number). A
    /// reader that published the table republishes it then. Cold: once per publish of a converted ledger.
    pub fn quote_rate_flips_after(&self, now_ms: i64) -> Option<i64> {
        let fx = self.fx.as_ref()?;
        let ttl_ms = fx.quote_rate_ttl_ms;
        fx.rates
            .values()
            .filter(|c| valid_rate(c.rate))
            .filter_map(|c| {
                if c.as_of_ms.saturating_sub(now_ms) > QUOTE_RATE_FUTURE_SKEW_MS {
                    Some(c.as_of_ms - QUOTE_RATE_FUTURE_SKEW_MS)
                } else if now_ms.saturating_sub(c.as_of_ms) <= ttl_ms {
                    Some(c.as_of_ms.saturating_add(ttl_ms.saturating_add(1)))
                } else {
                    None
                }
            })
            .min()
    }

    /// Whether a position is open in a symbol of the book quoted in `currency`. Reached only for a stale row.
    fn holds_quoted_in(&self, fx: &AccountLedgerFx, currency: Asset) -> bool {
        self.positions.iter().any(|((key, _), entry)| {
            entry.size != 0.0 && fx.symbols.get(&key.symbol).is_some_and(|s| s.currency == currency)
        })
    }

    /// Whether `symbol` is quoted in a currency other than the account's and the book holds NO rate row
    /// for that currency yet: the state of a mount DECLARED and not yet rated ([`Self::declare_quoted`]),
    /// the state [`Self::quote_leg`] answers `(1.0, true)` for. The fold asks it to refuse an
    /// externally-originated fill that would otherwise be booked at the venue's own unit, i.e. at par.
    /// `false` for every symbol of an account without a foreign-quoted one. (A row that is there and not a
    /// usable number is a hand-edited snapshot's and stays the valuation's `error!`, not this question.)
    ///
    /// The `len` compare first: every rate row belongs to some symbol's currency, so a currency without
    /// one needs more symbols than the book has rates, and a book with as many answers without a hash.
    #[inline]
    pub fn quote_unrated(&self, symbol: Symbol) -> bool {
        let Some(fx) = &self.fx else { return false };
        fx.symbols.len() > fx.rates.len()
            && fx.symbols.get(&symbol).is_some_and(|s| !fx.rates.contains_key(&s.currency))
    }

    /// Commissions, funding amounts and forced-close fees left out of the ledger because their currency
    /// could not be converted (see the module doc). Not snapshotted.
    pub fn commissions_unconverted(&self) -> u64 {
        self.fx.as_ref().map_or(0, |f| f.unconverted)
    }

    /// Commissions, funding amounts and forced-close fees that WERE booked, at a rate that was already older
    /// than the staleness window when the event happened (see the module doc). A signal, not a
    /// refusal. Not snapshotted.
    pub fn commissions_at_stale_rate(&self) -> u64 {
        self.fx.as_ref().map_or(0, |f| f.at_stale_rate)
    }

    /// `(commissions_unconverted, commissions_at_stale_rate)` in one `Option` test: what the published block carries
    /// (`VenueBlock::commissions_unconverted` / `commissions_at_stale_rate`), `(0, 0)` for an account without a
    /// foreign-quoted symbol.
    #[inline]
    pub fn fx_commission_counts(&self) -> (u64, u64) {
        match &self.fx {
            None => (0, 0),
            Some(f) => (f.unconverted, f.at_stale_rate),
        }
    }

    /// Admit `symbol` as quoted in `currency`, a currency other than the account's `account_currency`, at the
    /// rate `rate = (units, observed_at_ms)`; or REFRESH it (the same call is how a rate is renewed).
    /// `base` is the venue's own unit (folded to a sane factor first, as every value entering the
    /// money path is); `None` keeps the one a refresh already holds, else the account's default
    /// unit. Everything is judged before anything is written: an `Err` changes nothing, except that
    /// a `quote-rate-jump` records the refused rate so that the same one sent again is accepted.
    /// The words are the stable refusal reasons of `AdmitOutcome::Refused`:
    ///
    /// * `no-quote-rate`: no rate, or one that is not a finite number in `[1e-12, 1e12]`.
    /// * `quote-rate-future`: the rate is stamped more than [`QUOTE_RATE_FUTURE_SKEW_MS`] ahead of
    ///   `now_ms` (a µs or ns epoch, `i64::MAX`): it would pin the rate, see the constant.
    /// * `quote-rate-stale`: the rate was already older than the account's window
    ///   ([`Self::set_quote_rate_ttl_ms`], [`DEFAULT_QUOTE_RATE_TTL_MS`] unless set) at `now_ms`.
    /// * `quote-currency-changed`: the symbol is already booked under another currency.
    /// * `quote-rate-jump`: the rate moved by more than [`MAX_QUOTE_RATE_STEP`] from the standing one
    ///   and no earlier, distinct observation of it stands to confirm it (`AccountLedgerFxPendingRate::confirmed_by`).
    /// * `quote-rate-range`: the rate would push some symbol's value out of the representable range.
    ///
    /// `currency_value` and `account_ccy` are codes in `vike_model::currency_code`'s spelling, read once by the caller.
    ///
    /// A rate OLDER than the standing one for `currency` is not taken (the standing one is kept) and is
    /// not an error: the symbol is admitted at the standing rate. A rate that is taken is written
    /// into the effective row of EVERY symbol quoted in `currency`, in one copy-on-write of the grid.
    pub fn admit_quoted(
        &mut self,
        symbol: Symbol,
        currency_value: Asset,
        base: Option<ContractValue>,
        rate: Option<(f64, i64)>,
        account_ccy: Asset,
        now_ms: i64,
    ) -> Result<(), &'static str> {
        let base = base
            .or_else(|| self.fx.as_ref().and_then(|f| f.symbols.get(&symbol)).map(|s| s.base))
            .unwrap_or_else(|| self.contract_value_default())
            .folded();
        let Some((offered, as_of)) = rate.filter(|(r, _)| valid_rate(*r)) else {
            return Err("no-quote-rate");
        };
        // Only the PAST was ever bounded, and a stamp from the future pins the rate (see
        // `QUOTE_RATE_FUTURE_SKEW_MS`). `saturating_sub`: `i64::MAX` is a refusal, not an overflow.
        if as_of.saturating_sub(now_ms) > QUOTE_RATE_FUTURE_SKEW_MS {
            return Err("quote-rate-future");
        }
        // the first foreign symbol has no book yet: it is judged at the constant, as the book will start
        let ttl_ms = self.fx.as_ref().map_or(DEFAULT_QUOTE_RATE_TTL_MS, |f| f.quote_rate_ttl_ms);
        if now_ms.saturating_sub(as_of) > ttl_ms {
            return Err("quote-rate-stale");
        }
        if self
            .fx
            .as_ref()
            .and_then(|f| f.symbols.get(&symbol))
            .is_some_and(|s| s.currency != currency_value)
        {
            return Err("quote-currency-changed");
        }
        // The rate that will stand after this call: the offer, or the one already standing.
        let current = self.fx.as_ref().and_then(|f| f.rates.get(&currency_value)).copied();
        let standing = match current {
            None => AccountLedgerFxRate {
                name: Symbol::from(currency_value.word()),
                rate: offered,
                as_of_ms: as_of,
                pending: None,
            },
            Some(current) => match current.judge(offered, as_of, now_ms, ttl_ms) {
                Offer::Set => AccountLedgerFxRate {
                    name: current.name,
                    rate: offered,
                    as_of_ms: as_of,
                    pending: None,
                },
                Offer::Keep => current,
                Offer::Jump => {
                    if let Some(c) = self.fx.as_mut().and_then(|f| f.rates.get_mut(&currency_value))
                    {
                        // The memory is the EARLIEST observation of the rate it holds. An offer of
                        // that same rate is not a new memory whatever its stamp: stamped no later
                        // (the same refresh batch, a re-delivery) it is the same observation again,
                        // and stamped later but too soon to confirm it must not push the confirming
                        // time out by being repeated. Only a DIFFERENT rate, or a memory that has
                        // expired, is replaced, and only by a later observation.
                        let replace = match c.pending {
                            None => true,
                            Some(p) => {
                                p.expired(now_ms, ttl_ms)
                                    || (as_of > p.as_of_ms && !p.same_rate(offered))
                            }
                        };
                        if replace {
                            c.pending =
                                Some(AccountLedgerFxPendingRate { rate: offered, as_of_ms: as_of });
                        }
                    }
                    return Err("quote-rate-jump");
                }
            },
        };
        // Effective values at the standing rate, for this symbol and for every other symbol quoted
        // in `currency_value`: all of them representable, or nothing is written.
        let Some(effective) = base.in_account(standing.rate) else {
            return Err("quote-rate-range");
        };
        let mut siblings: Vec<(Symbol, ContractValue)> = Vec::new();
        if let Some(fx) = &self.fx {
            for (&s, row) in &fx.symbols {
                if row.currency == currency_value && s != symbol {
                    match row.base.in_account(standing.rate) {
                        Some(v) => siblings.push((s, v)),
                        None => return Err("quote-rate-range"),
                    }
                }
            }
        }
        let fx = self.fx.get_or_insert_with(|| Box::new(AccountLedgerFx::new(account_ccy)));
        fx.rates.insert(currency_value, standing);
        fx.symbols.insert(symbol, FxSymbol { currency: currency_value, base });
        let values = Arc::make_mut(&mut self.values);
        for (s, v) in siblings {
            values.insert(s.to_string(), v);
        }
        // Never the sparse rule here: a foreign symbol's row stays listed even when its effective
        // value happens to equal the default, because the snapshot walks this grid.
        values.insert(symbol.to_string(), effective);
        self.sync_value_handles();
        Ok(())
    }

    /// DECLARE `symbol` as quoted in `currency_value`, a currency other than the account's `account_currency`, WITHOUT a
    /// rate: the engine's MOUNTED symbol on a ledger that is not in the mount's money (EURUSD on a EUR
    /// account), set at assembly, before any order and before the node's first admission lands.
    /// `base` is the venue's own unit of the symbol (what the grid held for it, else the default).
    ///
    /// A declared symbol with no standing rate for its currency is the state `Self::quote_leg` already
    /// calls stale (`(1.0, true)`): its grid row is the BASE value (so a position on it is at least
    /// valued in its own unit, never at an invented number) and an OPENING order on it is denied
    /// `quote-rate-stale` while a covered reduce passes. Nothing is booked at par silently: the first
    /// admission that carries a rate (`Self::admit_quoted`) turns the declaration into a valuation.
    /// When the book already holds a usable rate for `currency_value` (another symbol quoted in it) the declared
    /// symbol takes it at once.
    ///
    /// Idempotent for the same currency; `quote-currency-changed` for another one; `quote-rate-range` when
    /// the standing rate would push the value out of the representable range (nothing is written).
    pub fn declare_quoted(
        &mut self,
        symbol: Symbol,
        currency_value: Asset,
        base: ContractValue,
        account_ccy: Asset,
    ) -> Result<(), &'static str> {
        match self.fx.as_ref().and_then(|f| f.symbols.get(&symbol)) {
            Some(held) if held.currency == currency_value => return Ok(()),
            Some(_) => return Err("quote-currency-changed"),
            None => {}
        }
        let base = base.folded();
        let standing = self
            .fx
            .as_ref()
            .and_then(|f| f.rates.get(&currency_value))
            .filter(|c| valid_rate(c.rate))
            .map(|c| c.rate);
        let effective = match standing {
            Some(rate) => base.in_account(rate).ok_or("quote-rate-range")?,
            None => base,
        };
        let fx = self.fx.get_or_insert_with(|| Box::new(AccountLedgerFx::new(account_ccy)));
        fx.symbols.insert(symbol, FxSymbol { currency: currency_value, base });
        // Listed even at par, like every foreign symbol: the snapshot walks this grid.
        Arc::make_mut(&mut self.values).insert(symbol.to_string(), effective);
        self.sync_value_handles();
        Ok(())
    }

    /// Take `symbol` OUT of the foreign-quoted book (`Engine::unadmit_symbol`, decision 0205): its
    /// currency row, its effective grid row and, once no other symbol is quoted in the currency, the
    /// currency's standing rate (a rate nothing is valued with is dead weight in the published table and would
    /// pass for a fresh one at the next admission). The book itself goes when its last symbol does, so an
    /// account that gave back every foreign symbol is the account that never held one (`has_foreign_quote`
    /// is `false` again). A symbol the book does not hold is a no-op. Cold: once per release.
    pub(super) fn release_quoted(&mut self, symbol: Symbol) {
        let Some(fx) = self.fx.as_mut() else { return };
        let Some(gone) = fx.symbols.shift_remove(&symbol) else { return };
        if !fx.symbols.values().any(|s| s.currency == gone.currency) {
            fx.rates.retain(|currency, _| *currency != gone.currency);
        }
        let empty = fx.symbols.is_empty();
        if self.values.contains_key(symbol.as_str()) {
            Arc::make_mut(&mut self.values).shift_remove(symbol.as_str());
        }
        if empty {
            self.fx = None;
        }
        // the symbol's base unit left the book even where no grid row went with it: a new values stamp either way
        self.sync_value_handles();
    }

    /// Recompute the effective grid rows of the foreign-quoted symbols (of `only` currency, or all)
    /// from their BASE values and standing rates. A row whose currency has no usable rate keeps its
    /// BASE (so a position there is at least valued in its own unit) and is stale (`quote_leg`) until
    /// a rate arrives. A currency with NO rate row is a symbol declared and not yet rated
    /// ([`Self::declare_quoted`]); a row that is there and not a usable number is said at `error!`:
    /// only a hand-edited snapshot has one.
    fn rewrite_effective(&mut self, only: Option<Asset>) {
        let Some(fx) = &self.fx else { return };
        let mut rows: Vec<(String, ContractValue)> = Vec::new();
        for (s, row) in &fx.symbols {
            if only.is_some_and(|c| c != row.currency) {
                continue;
            }
            let standing = fx.rates.get(&row.currency);
            let effective =
                standing.filter(|c| valid_rate(c.rate)).and_then(|c| row.base.in_account(c.rate));
            // No row at all is the state of a symbol DECLARED with no rate yet (the mount of a ledger
            // that is not in its money, `Account::declare_quoted`): legitimate, stale by `quote_leg`,
            // and not an error. A row that is there and unusable still is one.
            if effective.is_none() && standing.is_some() {
                tracing::error!(
                    target: "vike_execution::account",
                    symbol = %s,
                    currency = %row.currency,
                    "a foreign-quoted symbol has no usable rate: kept at its own unit and treated as \
                     stale until it is admitted again with one"
                );
            }
            rows.push((s.to_string(), effective.unwrap_or(row.base)));
        }
        if rows.is_empty() {
            return;
        }
        let values = Arc::make_mut(&mut self.values);
        for (s, v) in rows {
            values.insert(s, v);
        }
        self.sync_value_handles();
    }

    /// The commission of `fill` in the ledger's currency, when this account holds a foreign-quoted
    /// symbol, with the rate row it was converted at (`None` for a commission booked as stated); `None` when
    /// the commission is in a currency it cannot convert (see the module doc). A commission stated in the account's
    /// currency (or with no currency named) is as stated; one stated in the symbol's quote currency
    /// or in a THIRD currency the book holds a rate for is converted at that currency's rate; a
    /// symbol quoted in the account's own currency keeps the single-currency rule. Pure: it books
    /// and counts nothing, so the per-mount ledger ([`Self::applied_fx`]) reads the very number the
    /// account folded.
    pub(super) fn fx_commission(
        &self,
        value: ContractValue,
        fill: &FillEvent,
    ) -> Option<(f64, Option<AccountLedgerFxRate>)> {
        let Some(fx) = &self.fx else {
            return Some((Self::commission_in_quote(value, fill), None));
        };
        // As stated: no currency named, the account's own, or the coin commission of an INVERSE contract on
        // an account-quoted symbol (`commission_in_quote` converts that one at the fill price).
        let on_book = fx.symbols.contains_key(&fill.symbol);
        let Some(asset) = fill.commission_asset.filter(|asset| {
            *asset != fx.account_currency
                && (on_book || value.kind != vike_model::NotionalKind::Inverse)
        }) else {
            return Some((Self::commission_in_quote(value, fill), None));
        };
        // Any other currency needs a rate, whichever currency the SYMBOL is quoted in (the rule the
        // funding of the same symbol follows): the symbol's own quote currency (the commission a venue charges
        // in the instrument's currency, the common case) or a THIRD one, one hash lookup either way.
        // ...through the ONE commission rule a sheet values a stamped fill by (decision 0243 item 6)
        let row = fx.row_of(asset)?;
        let booked = vike_model::commission_in_account(
            fill.commission,
            Some(asset),
            fx.account_currency,
            asset,
            row.rate,
        )?;
        Some((booked, Some(row)))
    }

    /// A venue balance frame that names no balance in the account's currency, on a ledger with a
    /// foreign-quoted symbol (`Account::apply_account_state`): the ledger stops following the venue's
    /// cash, and the usual cause is an engine that was never told its account currency
    /// (`Engine::set_account_currency`, which a foreign-quoted admission requires, so the likelier
    /// cause today is a venue that spells it differently). Said at `error!` on the 1st, 10th,
    /// 100th... frame ([`worth_saying`]); a frame arrives per balance push, not per market message.
    pub(super) fn fx_balance_frame_unmatched(&mut self, quote_asset: Asset) {
        let Some(fx) = self.fx.as_mut() else { return };
        if let Some(times) = fx.seen("balance frame", quote_asset.word()) {
            tracing::error!(
                target: "vike_execution::account",
                account_ccy = %quote_asset,
                times,
                "a venue balance frame names no balance in the account's currency, so the ledger \
                 did NOT follow it: the engine's account currency is not the currency the venue \
                 states its cash in (or was never set)"
            );
        }
    }

    /// [`Self::fx_commission`], counting and saying the commission it leaves out (`0.0` for it) and flagging
    /// one converted at a stale rate. Out of line on purpose: `apply_fill` is the fold's own function and
    /// an account with no foreign-quoted symbol never reaches this.
    #[inline(never)]
    pub(super) fn fx_commission_booked(&mut self, value: ContractValue, fill: &FillEvent) -> f64 {
        match self.fx_commission(value, fill) {
            Some((charge, used)) => {
                if let (Some(row), Some(fx)) = (used, self.fx.as_mut()) {
                    fx.note_rate_used(row, fill.timestamp, "commission");
                }
                charge
            }
            None => {
                if let Some(fx) = self.fx.as_mut() {
                    fx.note_unconverted(
                        "commission",
                        vike_model::asset_word(&fill.commission_asset),
                    );
                }
                0.0
            }
        }
    }

    /// How `amount` of `what` ("funding", "liquidation fee") on `symbol`, stated in `currency`, reaches a
    /// ledger that holds a foreign-quoted symbol (the caller has checked it does; [`AccountLedgerFxBooking::Plain`]
    /// otherwise). A currency stated as the account's, or the coin of an inverse contract on an
    /// account-quoted symbol, books as stated (the single-currency fold after it, which converts a
    /// funding coin at the mark, is unchanged); any other, with a usable rate in the book (the
    /// symbol's own quote currency or a THIRD one), books times that rate, sign kept (funding
    /// RECEIVED stays income); one the book has no rate for is left out, counted and said. No currency stated (every producer today): left out on a foreign-quoted symbol, as
    /// stated on an account-quoted one, which is what the single-currency ledger always did.
    /// `event_ms` is the event's own timestamp, the time a conversion at a stale rate is judged at.
    /// The rule itself is [`Self::fx_stated_booking`]; this counts and says what that left out or converted at a
    /// stale rate.
    #[inline(never)]
    pub(super) fn fx_stated(
        &mut self,
        symbol: Symbol,
        currency: Option<Asset>,
        amount: f64,
        event_ms: i64,
        what: &'static str,
    ) -> AccountLedgerFxBooking {
        let booking = self.fx_stated_booking(symbol, currency, amount);
        let Some(fx) = self.fx.as_mut() else { return booking };
        match (&booking, currency) {
            (AccountLedgerFxBooking::Converted(_), Some(code)) => {
                if let Some(row) = fx.row_of(code) {
                    fx.note_rate_used(row, event_ms, what);
                }
            }
            (AccountLedgerFxBooking::LeftOut, Some(code)) => {
                fx.note_unconverted(what, code.word());
            }
            (AccountLedgerFxBooking::LeftOut, None) => fx.note_unconverted(what, symbol.as_str()),
            _ => {}
        }
        booking
    }

    /// The pure half of [`Self::fx_stated`], its ONE rule: how `amount` on `symbol`, stated in `currency`, reaches
    /// this ledger. It books, counts and says nothing, so a reader of what the account booked
    /// ([`Self::commission_of_liquidation`]) answers the very number the fold did.
    #[inline(never)]
    pub(super) fn fx_stated_booking(
        &self,
        symbol: Symbol,
        currency: Option<Asset>,
        amount: f64,
    ) -> AccountLedgerFxBooking {
        let Some(fx) = self.fx.as_ref() else { return AccountLedgerFxBooking::Plain };
        let on_book = fx.symbols.contains_key(&symbol);
        let Some(code) = currency else {
            return if on_book {
                AccountLedgerFxBooking::LeftOut
            } else {
                AccountLedgerFxBooking::Plain
            };
        };
        // The coin of an INVERSE contract on an account-quoted symbol is as stated, like its commission
        // (`fx_commission`): it is not a currency the book needs a rate for.
        let inverse = self.contract_value_of_key(symbol).kind == vike_model::NotionalKind::Inverse;
        if code == fx.account_currency || (inverse && !on_book) {
            return AccountLedgerFxBooking::Plain;
        }
        match fx.row_of(code) {
            Some(row) => AccountLedgerFxBooking::Converted(amount * row.rate),
            None => AccountLedgerFxBooking::LeftOut,
        }
    }

    /// What this account folded `fill` with, for the per-mount ledger (`AppliedFill::fx`): the
    /// effective contract value and the commission as booked. Call it after the fold; it reads, and
    /// counts nothing.
    pub fn applied_fx(&self, fill: &FillEvent) -> AppliedFx {
        let value = self.contract_value_of_key(fill.symbol);
        AppliedFx {
            value,
            charge: self.fx_commission(value, fill).map_or(0.0, |(charge, _)| charge),
        }
    }
}

/// How an amount of funding or a forced-close fee reaches the ledger ([`Account::fx_stated`]).
pub(super) enum AccountLedgerFxBooking {
    /// Book it as a single-currency ledger always did.
    Plain,
    /// Book this amount, already in the account's currency, instead.
    Converted(f64),
    /// Book nothing: it was counted ([`Account::commissions_unconverted`]) and said.
    LeftOut,
}

impl AccountLedgerFxBooking {
    /// The amount this booking puts in the ledger for `stated`, in the ledger's money: `stated` itself, the converted
    /// amount, or `0.0` for one left out. The one reading of the booking the liquidation fold
    /// ([`Account::apply_liquidation`]) and its reader ([`Account::commission_of_liquidation`]) share.
    /// How often: once per venue liquidation on an account that converts; never per fill or per bar.
    pub(super) fn booked(self, stated: f64) -> f64 {
        match self {
            AccountLedgerFxBooking::Plain => stated,
            AccountLedgerFxBooking::Converted(amount) => amount,
            AccountLedgerFxBooking::LeftOut => 0.0,
        }
    }
}
