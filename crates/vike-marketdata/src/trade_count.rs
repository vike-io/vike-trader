//! Trade-count bars: a bar of every `n` trades (the interval word `<n>t`,
//! [`count_of`](crate::interval::count_of)), one law for a backtest over stored trades and for a live
//! feed.
//!
//! - **Ordinals.** Every counted trade of a symbol's tape has an ordinal, numbered from one fixed
//!   origin: `0, 1, 2, …` at and after it, `-1, -2, …` before it. The caller says which ordinal its
//!   first trade has (`first_ordinal`) and the fold numbers on from there.
//! - **Bars.** Bar `k` holds the trades with ordinals in `[k·n, (k+1)·n)`, by floor division, so
//!   negative ordinals cut on the same edges. The count never restarts (not at midnight, a weekend or
//!   a restart): a bar spans midnight like any other instant, and nothing here reads a clock.
//! - **Skips.** A trade whose size is not a positive finite number, or whose price is not finite, is
//!   skipped and NOT counted. When `first_ordinal` is not on an edge (a multiple of `n`), the trades
//!   before the first edge are skipped as well: they belong to a bar whose start the fold never saw.
//!   So no partial bar is ever emitted, at the start or at the end (a bar closes on its `n`th trade).
//! - **The bar.** `open`/`high`/`low`/`close` from the prices, `volume` the sum of the sizes in trade
//!   order, `timestamp` the FIRST trade's time (the bar's open, as on every bar lane); `symbol`
//!   is `None`. Its CLOSE is the `n`th trade's time and travels BESIDE the
//!   bar: [`Bar`] has no close field, and a count bar has no fixed width to add to its open.
//!
//! [`TradeCountFold::push`] is the streaming form and [`TradeCountFold::from_trades`] its batch twin
//! over a slice; the two agree bit for bit.
//
// Engineering notes (not rendered): ONE continuous count, no reset at the day roll (the owner's
// ruling of 2026-12-01, "we break strategy if we break calculation of bars on tick"); the ordinal of
// a run's first trade is the caller's to count. The skip rule is `vike_orderflow::TickBarBuilder::push`'s
// (`size <= 0`) plus a non-finite price or size, prints the recorder refuses already
// (`vike_bridge_core::is_valid_trade`), so on a recorded tape the two count the same trades.

use crate::{Bar, TickTrade};

/// Whether the fold counts `t`: a positive finite size and a finite price.
fn counts(t: &TickTrade) -> bool {
    t.size > 0.0 && t.size.is_finite() && t.price.is_finite()
}

/// The streaming trade-count fold: feed it trades in tape order and it hands back each bar of `n`
/// trades as its `n`th trade arrives, with that trade's time as the bar's close. The module doc is the
/// law.
///
/// ```
/// use vike_marketdata::{TickTrade, TradeCountFold};
///
/// let trade = |ts: i64, price: f64| TickTrade {
///     timestamp: ts,
///     local_timestamp: 0,
///     price,
///     size: 1.0,
///     is_buyer_maker: false,
///     symbol: Default::default(),
/// };
/// // Bars of 2 trades; the first trade has ordinal 0, an edge.
/// let mut fold = TradeCountFold::new(2, 0);
/// assert!(fold.push(&trade(1_000, 100.0)).is_none());
/// let (bar, close) = fold.push(&trade(1_500, 101.0)).unwrap();
/// assert_eq!((bar.timestamp, bar.open, bar.close, bar.volume, close), (1_000, 100.0, 101.0, 2.0, 1_500));
/// ```
#[derive(Debug, Clone)]
pub struct TradeCountFold {
    /// Trades per bar, at least 1.
    n: i64,
    /// The ordinal the next counted trade takes.
    next: i64,
    /// The bar being filled: `None` before the first edge and right after a close.
    forming: Option<Bar>,
}

impl TradeCountFold {
    /// A fold of `n` trades per bar whose first counted trade has ordinal `first_ordinal`.
    ///
    /// # Panics
    ///
    /// When `n` is 0 ([`count_of`](crate::interval::count_of) never answers 0).
    #[must_use]
    pub fn new(n: u32, first_ordinal: i64) -> Self {
        assert!(n >= 1, "TradeCountFold n must be >= 1");
        Self { n: i64::from(n), next: first_ordinal, forming: None }
    }

    /// Fold one trade. When it is the `n`th trade of its bar, the closed bar and its close (this
    /// trade's time).
    pub fn push(&mut self, t: &TickTrade) -> Option<(Bar, i64)> {
        if !counts(t) {
            return None;
        }
        let at = self.next.rem_euclid(self.n);
        self.next += 1;
        if at == 0 {
            self.forming =
                Some(Bar::ohlcv(t.timestamp, t.price, t.price, t.price, t.price, t.size));
        } else {
            // Before the first edge there is no bar: this trade's bar opened before the fold began.
            let bar = self.forming.as_mut()?;
            bar.high = bar.high.max(t.price);
            bar.low = bar.low.min(t.price);
            bar.close = t.price;
            bar.volume += t.size;
        }
        if at == self.n - 1 { self.forming.take().map(|bar| (bar, t.timestamp)) } else { None }
    }

    /// The batch twin of [`TradeCountFold::push`]: fold a whole slice from `first_ordinal`, and
    /// answer the bars it closes and, index for index, their closes.
    ///
    /// # Panics
    ///
    /// When `n` is 0.
    #[must_use]
    pub fn from_trades(trades: &[TickTrade], n: u32, first_ordinal: i64) -> (Vec<Bar>, Vec<i64>) {
        assert!(n >= 1, "TradeCountFold n must be >= 1");
        let counted: Vec<&TickTrade> = trades.iter().filter(|t| counts(t)).collect();
        // The counted trades before the first edge, in `[0, n)`.
        let skip = (i64::from(n) - first_ordinal.rem_euclid(i64::from(n))) % i64::from(n);
        let (mut bars, mut closes) = (Vec::new(), Vec::new());
        for chunk in counted.get(skip as usize..).unwrap_or(&[]).chunks_exact(n as usize) {
            let (first, last) = (chunk[0], chunk[chunk.len() - 1]);
            let mut volume = 0.0;
            for t in chunk {
                volume += t.size;
            }
            bars.push(Bar::ohlcv(
                first.timestamp,
                first.price,
                chunk.iter().map(|t| t.price).fold(f64::NEG_INFINITY, f64::max),
                chunk.iter().map(|t| t.price).fold(f64::INFINITY, f64::min),
                last.price,
                volume,
            ));
            closes.push(last.timestamp);
        }
        (bars, closes)
    }
}

#[path = "trade_count_tests.rs"]
#[cfg(test)]
mod trade_count_tests;
