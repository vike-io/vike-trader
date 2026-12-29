//! A CONVERSION SERIES (decision 0243): the history of the pair that converts one quote currency into the
//! account's, and the RATE LAW that reads the rate of a moment off it. The simulator books through it
//! (`crates/vike-simulator/src/engine/sim_broker/conversion.rs`'s module doc is the booking) and vike-backtest builds it
//! from a store (`crates/vike-backtest/src/run/data_plan/conversion.rs`'s `load_conversions`). It sits beside the
//! engine's rate book because its staleness is the engine's rule (`unreliable_at`, in the parent module), asked with a
//! window of two of the pair's intervals.
//!
//! # The rule
//!
//! The rate at `t` is the CLOSE of the last bar of the pair that had CLOSED by `t` (a bar opened at
//! `ts` closes at `ts + interval`; `vike_marketdata::Bar::closed_at`, the one as-of rule an input reads
//! by too), never the close of the bar `t` falls in, and none before the first bar closes. The close is
//! turned the right way round by the pair's [`AccountPerQuoteLeg`], read off its name against the
//! ledger when the harness loaded it, through [`AccountPerQuote::of_mid`]: account-currency units per
//! ONE unit of the quote currency, multiplied into a quote amount, never divided. The answer is the one
//! quote-rate record, [`QuoteRate`], stamped with the close of the bar it is the close of.
//!
//! A rate whose bar closed more than TWICE the pair's interval before `t` is STALE
//! ([`ConversionSeries::stale_at`], asked at the clock, never stored): an OPENING order is denied on it, as the live
//! engine denies `quote-rate-stale`, and a reduce is never held up by it.
//!
//! # Fail closed, never par, but for the one declared exception
//!
//! Before the pair's first close there is no rate (`None`): no order can open a position on a symbol it books.
//!
//! The ONE exception is a series the harness marks [`ConversionSeries::par_where_missing`] (decision 0243,
//! amended by the owner's rulings of 2026-11-16: a USDT quote on a dollar ledger, the engine naming no
//! currency itself): wherever it has no rate, one unit of the quote is one unit of the ledger, a rate that is
//! never stale and stamped at the moment asked ([`ConversionSeries::par_at`] says which answer is that one): before
//! its first bar closes, and whenever the bar that should have closed last, one interval before the moment, is
//! missing (a hole, or past its last bar). Every other pair still fails closed as above.

use std::ops::Range;
use std::sync::Arc;

use vike_marketdata::Bar;
use vike_marketdata::interval::bar_close;
use vike_model::{AccountPerQuote, AccountPerQuoteLeg, Asset, QuoteRate};

use super::unreliable_at;

/// One quote currency's conversion series, as the harness loaded and judged it.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversionSeries {
    /// The quote currency it converts (`JPY`, `USDT`), read once where the series is built
    /// (`vike_model::currency_asset`), so [`Self::rate_at`] builds its record with no parse.
    pub quote_currency: Asset,
    /// The series read, in the input grammar (`dukascopy:USDJPY:1h`, `user-coinbase:coinbase:USDT-USD:1d`),
    /// for a refusal's words.
    pub pair: String,
    /// Which side of the pair the ledger is on (`AccountPerQuoteLeg::of_pair_name`).
    pub leg: AccountPerQuoteLeg,
    /// One bar's length in ms: a bar closes `interval_ms` after it opens.
    pub interval_ms: i64,
    /// Sorted by `ts`, each close a usable rate (the harness refused the run otherwise). Shared (`Arc`):
    /// every run over one load (a walk-forward's windows) holds the same series.
    pub bars: Arc<Vec<Bar>>,
    /// The run's symbols quoted in [`Self::quote_currency`], each BOOKED through this series (the simulator's
    /// booking). The engine names no currency: the harness says which symbols these are. A LINEAR contract each.
    pub symbols: Vec<String>,
    /// Wherever the series has no rate (before its first close, in a hole, past its last bar), one unit of the
    /// quote is worth one unit of the ledger instead of no rate at all (the module doc's one exception). The
    /// harness sets it, and only for the pair decision 0243's amendments of 2026-11-16 name; `false` is every
    /// other series, which fails closed there.
    pub par_where_missing: bool,
}

impl ConversionSeries {
    /// **The rate at `t`**: the close of the last bar that had closed by `t`, oriented by [`Self::leg`]; before
    /// the first bar closes, `None` (fail closed: no rate, no opening). On a [`Self::par_where_missing`] series,
    /// one-to-one wherever it has no rate ([`Self::par_at`]): before its first close, and when the last close in
    /// force is a whole interval or more old (the bar that should have closed since is missing).
    #[inline]
    #[must_use]
    pub fn rate_at(&self, t: i64) -> Option<QuoteRate> {
        self.rate_of_closed(self.bars.partition_point(|b| b.closed_at(self.interval_ms, t)), t)
    }

    /// **Whether [`Self::rate_at`] answers ONE TO ONE at `t`**, the declared exception of a
    /// [`Self::par_where_missing`] series (the module doc): a rate never stale. The stamp cannot say it: a par
    /// rate is stamped at the moment asked, and a real close can be stamped at that same moment.
    #[inline]
    #[must_use]
    pub fn par_at(&self, t: i64) -> bool {
        self.par_where_missing
            && self
                .par_of_closed(self.bars.partition_point(|b| b.closed_at(self.interval_ms, t)), t)
    }

    /// The rate at `t` once the first `closed` bars have closed: [`Self::rate_at`]'s answer, for a caller
    /// that counts the closed bars itself (the simulator's booking cursor steps the count once per bar).
    #[must_use]
    pub fn rate_of_closed(&self, closed: usize, t: i64) -> Option<QuoteRate> {
        let quote_currency = self.quote_currency;
        if self.par_of_closed(closed, t) {
            let account_per_quote = AccountPerQuote::IDENTITY;
            return Some(QuoteRate { quote_currency, account_per_quote, as_of_ms: t });
        }
        let bar = self.bars.get(closed.checked_sub(1)?)?;
        let account_per_quote = AccountPerQuote::of_mid(self.leg, bar.close).ok()?;
        let as_of_ms = bar_close(bar.timestamp, self.interval_ms);
        Some(QuoteRate { quote_currency, account_per_quote, as_of_ms })
    }

    /// Whether the answer once the first `closed` bars have closed is the par one at `t`: on a
    /// [`Self::par_where_missing`] series, before the first close, or when the last close is a whole interval or
    /// more old at `t`.
    fn par_of_closed(&self, closed: usize, t: i64) -> bool {
        self.par_where_missing
            && closed.checked_sub(1).is_none_or(|last| {
                self.bars.get(last).is_some_and(|b| {
                    t.saturating_sub(bar_close(b.timestamp, self.interval_ms)) >= self.interval_ms
                })
            })
    }

    /// **Whether a rate stamped `as_of_ms` is stale at `t`**: the engine's rule (`unreliable_at`), its window
    /// twice the series' interval: older than that, or stamped further ahead of `t` than the engine's skew. Never
    /// asked of a par rate ([`Self::par_at`]), which is never stale.
    #[inline]
    #[must_use]
    pub fn stale_at(&self, as_of_ms: i64, t: i64) -> bool {
        unreliable_at(as_of_ms, t, self.interval_ms.saturating_mul(2))
    }

    /// The moments `m` at which a cursor that has counted `closed` bars and stepped at `t` would step to the
    /// same answer: no further bar has closed by `m` (`Bar::closed_at`, the cursor's loop), and
    /// [`Self::rate_of_closed`] keeps its kind, a bar's rate or par, whose turn is found by that function's own
    /// test, `m - as_of >= interval`, which only ever turns once as `m` grows. Every field a booking reads of the
    /// rate is then the same (a par rate's `as_of_ms` is read by no booking, and staleness is asked at the clock:
    /// [`Self::stale_at`]). Empty when the turn cannot be told at the ends of `i64`: every step is then asked.
    #[must_use]
    pub fn steady_span(&self, closed: usize, t: i64) -> Range<i64> {
        let next =
            self.bars.get(closed).map_or(i64::MAX, |b| bar_close(b.timestamp, self.interval_ms));
        let (Some(last), true) = (closed.checked_sub(1), self.par_where_missing) else {
            return i64::MIN..next; // one kind of answer whatever the moment
        };
        let as_of = bar_close(self.bars[last].timestamp, self.interval_ms);
        let par = |m: i64| m.saturating_sub(as_of) >= self.interval_ms;
        let turn = as_of.saturating_add(self.interval_ms);
        if !par(turn) || turn == i64::MIN || par(turn - 1) {
            return t..t;
        }
        if par(t) { turn..next } else { i64::MIN..turn.min(next) }
    }
}

#[cfg(test)]
#[path = "series_tests.rs"]
mod series_tests;
