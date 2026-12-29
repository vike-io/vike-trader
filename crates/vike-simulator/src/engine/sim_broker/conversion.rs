//! A symbol QUOTED in another currency than the run's ledger (decision 0243, phase 2): the BOOKING of a
//! symbol's money at the rate a run converts its quote currency into the ledger by, read off the history of the
//! conversion pair the profile names for it (`account.conversion` in vike-backtest, which loads and judges the
//! series before any price is read). [`crate::StrategyEngineConfig::conversions`] lists the series and the symbols
//! each one books; every other symbol is booked in its own quote currency, as every run was before.
//!
//! The rate of a moment, its staleness and the one-to-one exception are the series' own law,
//! [`vike_execution::ConversionSeries`] (`crates/vike-execution/src/account/fx/series.rs`'s module doc): the close of
//! the last bar of the pair closed by then, stale past twice the pair's interval by the engine's rule. This module
//! steps a cursor through it and books what it answers.
//!
//! # Where the rate enters: the booking, never the fill law
//!
//! `vike_fills` prices a fill and its fee in the symbol's OWN quote currency and knows no ledger. The rate
//! enters where money is booked, in ONE arithmetic: the symbol's per-symbol value
//! (`OrderBrokerSimulator::value_of_index`) is its quote-currency value times the rate in force,
//! `vike_model::ContractValue::in_account`, the live engine's own (decision 0183, item 2). So the cash leg
//! and the equity mark, the trade fold, margin, liquidation and every sizer, which all read that value,
//! are in the ledger's money with no edit of their own. Two numbers are the VENUE's, in its quote
//! currency, and stay there until booked: a fill's fee is priced on the quote-currency value and then
//! multiplied by the rate (the live engine's `fill.commission * rate` for a fee stated in the quote
//! currency, decision 0183 item 9), and the grid's `min_notional` is compared with the quote-currency
//! notional (a venue number is never converted to meet the engine's, decision 0183 item 3).
//!
//! ONE fee is the ACCOUNT's and no rate touches it: a commission the run states as a MONEY AMOUNT
//! (`per_order`, `per_contract`: `vike_model::Commission::is_in_account_currency`, carried here as
//! [`crate::StrategyEngineConfig::commission_in_account_currency`]). The fill law returns the stated amount
//! and it is booked as stated (`OrderBrokerSimulator::commission_rate_of`), the live engine's rule for a
//! commission stated in the account's currency (decision 0183 item 9). A percent, a schedule no unit names,
//! a symbol's own schedule row and a delivery fee are priced on the fill's value and convert with it.
//!
//! A symbol's own row whose MONEY AMOUNT the venue states in the account's currency
//! ([`crate::StrategyEngineConfig::commission_schedules_in_account_currency`]: ibkr's FX minimum of 2.00 dollars, the
//! owner's word of 2026-12-27) converts with the fill too, and lands on the stated amount: where the rate moves
//! the row is written in quote money (`vike_model::CommissionSchedule::in_quote`, the one law the paper book and
//! the vector kernel call), so the fill reads one row and nothing is added to it.
//!
//! # When the rate moves: once per bar of the pair
//!
//! [`OrderBrokerSimulator::advance_quote_rates`] steps each symbol's cursor past the pair's bars that had
//! closed by the event's time and writes the new value once; no fill looks a rate up. Both run loops call
//! it where the event's time is set, before anything of the event books, so every number of an event (its
//! fills, its funding, its marks, the strategy's sizing) is at the rate in force when the event began.
//!
//! A held position's ENTRY notional moves to the new rate in that same step (`cash` moves by the
//! difference of its two cash legs at the entry price): the margin-account convention of decision 0183,
//! item 4. A close realizes the quote PnL at the rate in force when it fills, the unrealized PnL and the
//! margin are at the rate now, and no entry rate is stored; equity moves by the open quote PnL times the
//! change of rate and by nothing else.
//!
//! # Fail closed, never par, but for the series' one declared exception
//!
//! Before the pair's first close, and while the rate in force is stale, an OPENING order on the symbol is
//! refused `quote-rate-stale` (the live gate's word, `vike_risk::RiskGate`); a covered reduce is never
//! held up. With no rate yet the symbol carries its quote-currency value, which books nothing: no order can
//! open a position there. A one-to-one rate of a `par_where_missing` series (`ConversionSeries::par_at`) is never
//! stale.
//!
//! An empty [`crate::StrategyEngineConfig::conversions`] (every run that names no pair) keeps an EMPTY
//! table, so it pays one `is_empty` per event and one `Vec::get` per fill, and books every number it booked
//! before this module existed, bit for bit.

use std::ops::Range;

use vike_execution::ConversionSeries;
use vike_model::{AccountPerQuote, ContractValue, QuoteRate};

use super::ledger_events::{LedgerEvent, LedgerEventKind};
use super::state::OrderBrokerSimulator;

/// One symbol's booking through a [`ConversionSeries`], as the run steps through it.
pub(crate) struct QuoteConversionCursor {
    /// The symbol's value in its QUOTE currency: what the run stated for it.
    pub(crate) quote_value: ContractValue,
    /// Its series, an index into `OrderBrokerSimulator::conversions`.
    series: usize,
    /// How many of the series' bars had closed by the last advance.
    closed: usize,
    /// The rate in force, `None` before the series' first close (one-to-one wherever it has none on a
    /// [`ConversionSeries::par_where_missing`] series).
    current: Option<QuoteRate>,
    /// Whether [`Self::current`] is the series' one-to-one answer ([`ConversionSeries::par_at`] where it was put
    /// in force), which is never stale.
    par: bool,
    /// The moments at which a step would book exactly what the last one did ([`ConversionSeries::steady_span`]),
    /// so `advance_quote_rates` passes the cursor by. Empty until its first step.
    steady: Range<i64>,
    /// The symbol's fills are charged the run's own commission and it is a money amount of the ACCOUNT's
    /// currency ([`crate::StrategyEngineConfig::commission_in_account_currency`]): booked as stated, no rate.
    commission_in_account_currency: bool,
    /// The symbol's own table row as the venue states it, when its money amount is the ACCOUNT's currency
    /// ([`crate::StrategyEngineConfig::commission_schedules_in_account_currency`]): what `advance_quote_rates` writes
    /// in quote money at each new rate. `None` for every other symbol, whose row is never rewritten.
    commission_stated: Option<vike_model::CommissionSchedule>,
}

impl QuoteConversionCursor {
    /// ⚠ A LAST line of defence, as `StrategyEngine::new`'s other asserts: the harness refuses such a run
    /// in words before it builds one.
    pub(crate) fn new(
        quote_value: ContractValue,
        series: usize,
        of: &ConversionSeries,
        commission_in_account_currency: bool,
        commission_stated: Option<vike_model::CommissionSchedule>,
    ) -> Self {
        assert!(
            quote_value.kind == vike_model::NotionalKind::Linear,
            "a conversion books a LINEAR contract: an inverse one makes the run a coin ledger"
        );
        assert!(
            of.bars.is_sorted_by_key(|b| b.timestamp),
            "a conversion series must be sorted by ts"
        );
        // One-to-one until the first close on a `par_where_missing` series, whose value is then the quote
        // value it already carries (times one); no rate at all on any other.
        let current = of.rate_of_closed(0, i64::MIN);
        let par = of.par_where_missing;
        QuoteConversionCursor {
            quote_value,
            series,
            closed: 0,
            current,
            par,
            steady: 0..0,
            commission_in_account_currency,
            commission_stated,
        }
    }
}

impl OrderBrokerSimulator {
    /// Put in force, for every converted symbol, the close of the last bar of its pair that had closed
    /// by `t`, and write the symbol's value at it (the module doc): once per bar of the pair. The entry
    /// notional of a held position moves to the new rate in the same step, so equity changes by the open
    /// quote PnL times the change of rate. A no-op for a run that names no conversion.
    pub(crate) fn advance_quote_rates(&mut self, t: i64) {
        for (si, cursor) in self.quote_conversion_by_si.iter_mut().enumerate() {
            let Some(c) = cursor else { continue };
            if c.steady.contains(&t) {
                continue; // the last step's answer, which it already booked
            }
            let series = &self.conversions[c.series];
            let before = c.closed;
            while series.bars.get(c.closed).is_some_and(|b| b.closed_at(series.interval_ms, t)) {
                c.closed += 1;
            }
            c.steady = series.steady_span(c.closed, t);
            // A `par_where_missing` series is asked at every step: a bar that should have closed by now and
            // did not (a hole, past the last) turns its rate to one without any new close.
            if c.closed == before && !series.par_where_missing {
                continue;
            }
            // A close that is no rate (the harness refused such a series) keeps the last one: never par.
            let Some(now) = series.rate_of_closed(c.closed, t) else { continue };
            // `None` only for a product past f64's range: the last value stands, never par.
            let Some(value) = c.quote_value.in_account(now.account_per_quote.get()) else {
                continue;
            };
            // A table row whose money amount is the account's: written in quote money at the new rate, the shared
            // law's one call here (`None`, an amount past f64's range: the last row stands, as the value above).
            if let Some(quoted) =
                c.commission_stated.and_then(|row| row.in_quote(now.account_per_quote.get()))
                && let Some(slot) = self.fee_by_si.get_mut(si)
            {
                *slot = Some(quoted);
            }
            c.current = Some(now);
            c.par = series.par_at(t);
            let old = self.value_by_si[si];
            if value == old {
                continue;
            }
            let pos = self.symbol[si].pos;
            let moved = old.cash_leg(pos.size, pos.average_price)
                - value.cash_leg(pos.size, pos.average_price);
            self.cash += moved;
            self.value_by_si[si] = value;
            // `log_ledger`'s push, spelled out: the cursor borrow above holds `self`.
            if let Some(log) = &mut self.ledger_events {
                let kind = LedgerEventKind::Revalue { value, cash: moved };
                log.push(LedgerEvent { step: self.step as u32, si: si as u32, kind });
            }
        }
    }

    /// The rate a fee on `symbols[si]` is booked at: the rate in force for a converted symbol, `None` for a
    /// symbol booked in its own quote currency (and for a converted one before its first rate, where no
    /// order can open, so nothing books). A fee priced in the QUOTE currency: a venue's table (a delivery fee),
    /// and what values a leg; the run's own commission asks [`Self::commission_rate_of`].
    #[inline]
    pub(crate) fn quote_rate_of(&self, si: usize) -> Option<AccountPerQuote> {
        let c = self.quote_conversion_by_si.get(si)?.as_ref()?;
        c.current.as_ref().map(|r| r.account_per_quote)
    }

    /// The rate the COMMISSION of a fill of `symbols[si]` is booked at: [`Self::quote_rate_of`], and `None`
    /// (booked as stated) where it is a money amount the run states in the account's currency
    /// ([`crate::StrategyEngineConfig::commission_in_account_currency`]), which no rate touches.
    /// How often: once per fill; a run that names no conversion pays the one `Vec::get` it paid before.
    #[inline]
    pub(crate) fn commission_rate_of(&self, si: usize) -> Option<AccountPerQuote> {
        let c = self.quote_conversion_by_si.get(si)?.as_ref()?;
        if c.commission_in_account_currency {
            return None;
        }
        c.current.as_ref().map(|r| r.account_per_quote)
    }

    /// `symbols[si]`'s value in its QUOTE currency, what the venue's own numbers are in (the fee the fill
    /// law prices, the grid's `min_notional`): [`Self::value_of_index`] for a symbol the run does not convert.
    #[inline]
    pub(crate) fn quote_value_of_index(&self, si: usize) -> ContractValue {
        match self.quote_conversion_by_si.get(si) {
            Some(Some(c)) => c.quote_value,
            _ => self.value_by_si[si],
        }
    }

    /// Whether `symbols[si]` is converted and its rate is stale at the engine's clock: none in force yet,
    /// or the one in force is older than twice its pair's interval ([`ConversionSeries::stale_at`]); the
    /// one-to-one rate of a [`ConversionSeries::par_where_missing`] series never is.
    pub(crate) fn quote_rate_stale(&self, si: usize) -> bool {
        let Some(Some(c)) = self.quote_conversion_by_si.get(si) else { return false };
        let series = &self.conversions[c.series];
        c.current.as_ref().is_none_or(|r| !c.par && series.stale_at(r.as_of_ms, self.judge_now()))
    }

    /// The refusal of an order of `side_sign` · `size` on `symbols[si]` while its rate is stale, the live
    /// gate's (`vike_model::RefusalOrderDenial::QuoteRateStale`), or `None`: a covered reduce is never held up
    /// (`vike_model::is_covered_reduce`, the gate's own predicate), and a symbol the run does not convert is never
    /// stale.
    pub(super) fn quote_stale_refusal(
        &self,
        si: usize,
        side_sign: i32,
        size: f64,
    ) -> Option<vike_model::RefusalOrderDenial> {
        if !self.quote_rate_stale(si) {
            return None;
        }
        let (position, size) = self.cover_on_lot(si, side_sign, size);
        (!vike_model::is_covered_reduce(side_sign, position, size))
            .then_some(vike_model::RefusalOrderDenial::QuoteRateStale)
    }
}
