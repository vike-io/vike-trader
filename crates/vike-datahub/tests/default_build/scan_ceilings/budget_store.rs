//! The double: `BudgetOnlyStore`, which answers budgeted range reads and panics on a whole one.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;

use vike_data::HistoryStoreError;

use super::*;

// ------------------------------------------------------------------------------------------------
// The double
// ------------------------------------------------------------------------------------------------

/// A `HistoryStore` that answers every range read's BUDGETED form from planted rows and REFUSES TO BE
/// READ WHOLE — `load_bars_bounded.rs`'s `HeadOnlyStore`, for the nine verbs here and `LoadBars`.
///
/// ⚠ Every unbudgeted read PANICS — and so does a budgeted read handed `None` or `Some(0)`, which the
/// store contract reads as the whole range. A handler that reads its range gets no answer out of
/// this store at all: its connection thread dies and the client sees the socket drop. It counts the
/// attempt first, so a swallowed panic would still leave a nonzero [`Self::loads`].
///
/// Its budgeted reads honour the contract and no more: a complete prefix holding at least `n` stored
/// rows — and [`OVERSHOOT`] rows more where the range has them, the way a real store answers in
/// whole storage blocks — counting a book event as its `levels` stored rows.
pub(super) struct BudgetOnlyStore {
    rows: Vec<Planted>,
    /// Bid levels per book/depth event.
    levels: usize,
    /// Every budgeted read: `(verb, range, n)`.
    asked: Mutex<Vec<(Kind, TimestampRange, usize)>>,
    loads: AtomicUsize,
}

const OVERSHOOT: usize = 3;

/// What [`BudgetOnlyStore`] answers for `n` stored rows of `rows` (a range's rows): a complete
/// prefix holding at least `n` stored rows, plus [`OVERSHOOT`] where there are more — each row
/// standing for `per_row` stored rows.
pub(super) fn head_of(rows: &[Planted], n: usize, per_row: usize) -> Vec<Planted> {
    let want = n.saturating_add(OVERSHOOT);
    let (mut take, mut stored) = (0usize, 0usize);
    while take < rows.len() && stored < want {
        stored += per_row;
        take += 1;
    }
    while take > 0 && take < rows.len() && rows[take].0 == rows[take - 1].0 {
        take += 1; // complete: never cut inside a timestamp
    }
    rows[..take].to_vec()
}

impl BudgetOnlyStore {
    pub(super) fn new(rows: Vec<Planted>, levels: usize) -> Self {
        Self { rows, levels, asked: Mutex::new(Vec::new()), loads: AtomicUsize::new(0) }
    }
    pub(super) fn asked(&self) -> Vec<(Kind, TimestampRange, usize)> {
        self.asked.lock().unwrap().clone()
    }
    pub(super) fn loads(&self) -> usize {
        self.loads.load(Ordering::SeqCst)
    }

    fn whole(&self, what: &str) -> ! {
        self.loads.fetch_add(1, Ordering::SeqCst);
        panic!(
            "BudgetOnlyStore: {what} read the WHOLE range — a range verb must ask its budgeted read \
             for what it can answer and never materialise the client's range"
        );
    }

    /// The contract's head: a complete prefix of `range` holding at least `n` stored rows.
    fn head(
        &self,
        kind: Kind,
        venue: &str,
        symbol: &str,
        range: TimestampRange,
        n: usize,
    ) -> Vec<Planted> {
        assert_eq!((venue, symbol), (VENUE, SYMBOL), "the asked-for series");
        self.asked.lock().unwrap().push((kind, range, n));
        let per_row = match kind {
            Kind::Book | Kind::Depth => self.levels,
            _ => 1,
        };
        head_of(&in_range(&self.rows, range), n, per_row)
    }

    fn budget(&self, kind: Kind, budget: Option<usize>) -> usize {
        budget
            .filter(|b| *b > 0)
            .unwrap_or_else(|| self.whole(&format!("{kind:?} with budget {budget:?}")))
    }
}

impl HistoryStore for BudgetOnlyStore {
    // ---- the budgeted reads under test --------------------------------------------------------
    fn load_bars_head(
        &self,
        v: SeriesOrigin,
        s: &str,
        interval: BarInterval,
        r: TimestampRange,
        n: usize,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        assert_eq!(Some(interval), BarInterval::from_word(INTERVAL), "the asked-for bar series");
        Ok(self.head(Kind::Bars, v.word(), s, r, n).iter().map(bar).collect())
    }
    fn scan_quotes_capped(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        b: Option<usize>,
    ) -> Result<Vec<TickQuote>, HistoryStoreError> {
        let n = self.budget(Kind::Quotes, b);
        Ok(self.head(Kind::Quotes, v.word(), s, r, n).iter().map(quote).collect())
    }
    fn scan_trades_capped(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        b: Option<usize>,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        let n = self.budget(Kind::Trades, b);
        Ok(self.head(Kind::Trades, v.word(), s, r, n).iter().map(trade).collect())
    }
    fn scan_book_updates_capped(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        b: Option<usize>,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        let n = self.budget(Kind::Book, b);
        Ok(self.head(Kind::Book, v.word(), s, r, n).iter().map(|p| book(p, self.levels)).collect())
    }
    fn scan_depth_capped(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        b: Option<usize>,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        let n = self.budget(Kind::Depth, b);
        Ok(self.head(Kind::Depth, v.word(), s, r, n).iter().map(|p| book(p, self.levels)).collect())
    }
    fn scan_cohort_capped(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        b: Option<usize>,
    ) -> Result<Vec<CohortRow>, HistoryStoreError> {
        let n = self.budget(Kind::Cohort, b);
        Ok(self.head(Kind::Cohort, v.word(), s, r, n).iter().map(cohort).collect())
    }
    fn scan_perp_metrics_capped(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        b: Option<usize>,
    ) -> Result<Vec<PerpMetric>, HistoryStoreError> {
        let n = self.budget(Kind::Perp, b);
        Ok(self.head(Kind::Perp, v.word(), s, r, n).iter().map(perp).collect())
    }
    fn scan_equity_capped(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        b: Option<usize>,
    ) -> Result<Vec<EquitySample>, HistoryStoreError> {
        let n = self.budget(Kind::Equity, b);
        Ok(self.head(Kind::Equity, v.word(), s, r, n).iter().map(equity).collect())
    }
    fn scan_execution_fills_head(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        n: usize,
    ) -> Result<Vec<ExecFillRow>, HistoryStoreError> {
        Ok(self.head(Kind::ExecFills, v.word(), s, r, n).iter().map(fill).collect())
    }
    fn scan_execution_orders_head(
        &self,
        v: SeriesOrigin,
        s: &str,
        r: TimestampRange,
        n: usize,
    ) -> Result<Vec<ExecOrderRow>, HistoryStoreError> {
        Ok(self.head(Kind::ExecOrders, v.word(), s, r, n).iter().map(order).collect())
    }

    // ---- the unbudgeted reads: each one is the defect this file exists to catch ----------------
    fn scan_quotes(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<TickQuote>, HistoryStoreError> {
        self.whole("scan_quotes")
    }
    fn scan_trades(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        self.whole("scan_trades")
    }
    fn scan_book_updates(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.whole("scan_book_updates")
    }
    fn scan_depth(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<L2BookUpdate>, HistoryStoreError> {
        self.whole("scan_depth")
    }
    fn scan_cohort(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<CohortRow>, HistoryStoreError> {
        self.whole("scan_cohort")
    }
    fn scan_perp_metrics(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<PerpMetric>, HistoryStoreError> {
        self.whole("scan_perp_metrics")
    }
    fn scan_equity(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: TimestampRange,
    ) -> Result<Vec<EquitySample>, HistoryStoreError> {
        self.whole("scan_equity")
    }
    fn scan_exec_fills(
        &self,
        _: SeriesOrigin,
        _: &str,
    ) -> Result<Vec<ExecFillRow>, HistoryStoreError> {
        self.whole("scan_exec_fills")
    }
    fn scan_exec_orders(
        &self,
        _: SeriesOrigin,
        _: &str,
    ) -> Result<Vec<ExecOrderRow>, HistoryStoreError> {
        self.whole("scan_exec_orders")
    }
    fn load_bars(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: BarInterval,
        _: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        self.whole("load_bars")
    }

    // ---- inert stubs: this double exists for the range reads and nothing else ------------------
    vike_data::hist_store_stubs!(inert: writes, scan_symbol_properties);
}
