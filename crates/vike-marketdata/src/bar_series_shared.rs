//! `BarSeriesShared`: one symbol's bars as a run holds them, a range of a series that every run over it
//! shares, so a run over part of loaded bars copies none (the owner's yes of 2026-11-20).
//!
//! A walk-forward loads its bars once; each window, its training half, each searched point and each
//! permuted history then runs on a view of them ([`BarSeriesShared::slice`]). The simulator's
//! `StrategyEngine::new_shared` takes these views (`StrategyEngine::new` a `Vec<Bar>` as before, a series of
//! its own, never copied), and the run reads the bars as the slice the view derefs to, so no engine law sees
//! which it was handed. The core's history stepper files one through `CoreStepper::series_view`
//! ([`BarSeriesShared::into_buffers`]). It sits here, below both engines, so the two read one loaded
//! series (the owner's yes of 2026-12-15).

use std::ops::{Deref, Range};
use std::sync::Arc;

use crate::{Bar, Symbol};

/// One symbol's bars for a run: `range` of a series shared by every view cut from it.
///
/// A TRADE-COUNT series (`"60t"`, decision 0315) carries each bar's CLOSE beside it, index for index
/// ([`Self::counted`], [`Self::closes`]): such a bar has no fixed width, so the run reads its own (close − open)
/// where a time series reads the interval's. A view cut from it keeps the same closes.
#[derive(Debug, Clone)]
pub struct BarSeriesShared {
    series: Arc<Vec<Bar>>,
    range: Range<usize>,
    /// A trade-count series' closes, index for index with `series`; `None` for time bars. Its own `Arc` beside the
    /// bars', so the time path reads the bars as main does: the closes behind the bars' one `Arc` moved the
    /// portfolio rows' codegen, +254 instr/step on `folio-sim 10000 100` (F0 2026-12-01).
    closes: Option<Arc<Vec<i64>>>,
}

impl BarSeriesShared {
    /// The whole of a trade-count series: `bars` and, index for index, their closes. Panics when the two lengths
    /// differ.
    #[must_use]
    pub fn counted(bars: Vec<Bar>, closes: Vec<i64>) -> Self {
        assert_eq!(bars.len(), closes.len(), "one close per trade-count bar");
        Self { range: 0..bars.len(), series: Arc::new(bars), closes: Some(Arc::new(closes)) }
    }

    /// Each bar's close, index for index with the view's bars: `Some` for a trade-count series alone.
    #[must_use]
    #[inline]
    pub fn closes(&self) -> Option<&[i64]> {
        self.closes.as_deref().map(|closes| &closes[self.range.clone()])
    }

    /// Bars `range` of this view (indices into the view), on the same series: no bar is copied. Panics on a
    /// range outside the view, as slicing does.
    #[must_use]
    pub fn slice(&self, range: Range<usize>) -> Self {
        let _ = &self[range.clone()]; // the slice's own bounds check
        let start = self.range.start;
        Self {
            series: Arc::clone(&self.series),
            range: start + range.start..start + range.end,
            closes: self.closes.clone(),
        }
    }

    /// Every bar tagged with `symbol`, the bare name live hands a strategy too, never joined with the run's venue
    /// (decision 0290; the owner's Q1 of 2026-12-02) (`StrategyEngine::new_shared` calls this): a view already
    /// tagged is kept as it is, a series of its own is tagged in place, and only a view of a series shared with
    /// others is copied, once, to tag it. A caller that tags before it cuts views (a walk-forward's pre-flight) has
    /// every run copy nothing.
    #[must_use]
    pub fn tagged(mut self, symbol: &str) -> Self {
        let id = Symbol::new(symbol);
        if self.iter().all(|bar| bar.symbol == Some(id)) {
            return self;
        }
        if self.range != (0..self.series.len()) || Arc::get_mut(&mut self.series).is_none() {
            // the copy keeps the view's closes
            let closes = self.closes().map(<[i64]>::to_vec);
            self = Self::from(self.to_vec());
            self.closes = closes.map(Arc::new);
        }
        // a series of its own here (in place, or the copy above), so this never clones
        for bar in Arc::make_mut(&mut self.series).iter_mut() {
            bar.symbol = Some(id);
        }
        self
    }

    /// The view's bars and, for a trade-count series, their closes, each as ONE buffer holding exactly the view's:
    /// the series' own buffers, moved out with no bar copied, when the view is all of it; else a copy of the view's,
    /// made once. For a reader whose history is a whole buffer (the core's history stepper files a view through it).
    #[must_use]
    pub fn into_buffers(self) -> (Arc<Vec<Bar>>, Option<Arc<Vec<i64>>>) {
        if self.range == (0..self.series.len()) {
            return (self.series, self.closes);
        }
        let closes = self.closes().map(|closes| Arc::new(closes.to_vec()));
        (Arc::new(self.to_vec()), closes)
    }
}

impl From<Vec<Bar>> for BarSeriesShared {
    /// The whole of `bars`, moved in: no bar is copied.
    fn from(bars: Vec<Bar>) -> Self {
        Self { range: 0..bars.len(), series: Arc::new(bars), closes: None }
    }
}

impl Deref for BarSeriesShared {
    type Target = [Bar];

    #[inline]
    fn deref(&self) -> &[Bar] {
        &self.series[self.range.clone()]
    }
}

#[cfg(test)]
#[path = "bar_series_shared_tests.rs"]
mod bar_series_shared_tests;
