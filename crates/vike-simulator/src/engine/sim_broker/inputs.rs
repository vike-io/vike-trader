//! The as-of view of a run's INPUTS (decision 0271): each a stored series the strategy declares by name
//! (`vike_model::Strategy::inputs`) and reads by its PLACE there (`vike_model::InputId`), answered through
//! `vike_model::OrderBroker::input` as the last of its bars that had CLOSED by the current event. The names are
//! matched to the view's series ONCE, when the run is built ([`InputView::set_places`]); no read compares one.
//!
//! # The rule
//!
//! A bar of interval `I` opened at `ts` closes at `ts + I`. An event at `t` sees the last bar with
//! `ts + I <= t`: a bar closing exactly at `t` is seen, the bar in progress at `t` never is, and
//! nothing is seen before the first bar closes. On the bar lane the strategy decides at its bar's
//! CLOSE, so `StrategyEngine::run` moves the view to `bar.ts + bar_ms` before the `on_bar` fan-out, and
//! to the bar's OPEN before the fills of the step (a fill's hook inside the bar sees no input bar that
//! closed after the bar opened). On the tick lane the event is the tick.
//!
//! A `perp_metrics:VENUE:SYMBOL` input (decision 0328, verdict 4) holds rows, not bars
//! ([`InputSeries::perp_metrics`]), answered through `vike_model::OrderBroker::perp_metrics`. A row has no width:
//! an event at `t` sees every row with `ts <= t`, at the same moments a bar input is read (a bar step's close, a
//! fill's bar open, the tick).
//!
//! The short form `perp_metrics` (the reader's own perp) is one such series PER SYMBOL of the run, each with its
//! symbol ([`InputSeries::of_symbol`]), answered through `vike_model::OrderBroker::perp_metrics_of` by the symbol's
//! slot: [`InputView::set_places`] files each slot's series once, when the run is built. A name several series carry
//! is no one series, so in a run of several symbols the short form's place answers nothing through `perp_metrics`.
//!
//! # The whole series (decision 0271's amendment of 2026-11-14)
//!
//! `vike_model::OrderBroker::input_whole` reads an input's bars still to come: every bar the view holds on
//! the run's LAST event ([`InputView::end_at`], set once by each run loop before its first event), so no
//! bar the loader read past the run as a guard is ever shown. Served only when
//! `crate::StrategyEngineConfig::input_whole` says the run's strategy file is backtest-only; `None`
//! otherwise.
//!
//! # The cost
//!
//! Time only moves forward, so each input keeps how many of its bars have closed and steps past a bar
//! once: [`InputView::advance_to`] is O(1) per input BAR (and per perp-metrics row) over the whole run, never a search per event or
//! per order, and [`InputView::closed_bars`] reads the count. A run with no input pays one empty loop
//! per event.

use vike_marketdata::{Bar, PerpMetric};
use vike_model::InputId;

/// One input of [`Inputs::series`]: the name the strategy reads it by, the length of one of its bars
/// in ms, and its bars (sorted by `ts` at construction); or, for a `perp_metrics:VENUE:SYMBOL` input (decision
/// 0328), no bar and its `perp_metrics` rows, one per `ts` (sorted at construction), each seen once `now >= ts`.
#[derive(Debug, Clone, PartialEq)]
pub struct InputSeries {
    pub name: String,
    pub interval_ms: i64,
    pub bars: Vec<Bar>,
    pub perp_metrics: Vec<PerpMetric>,
    /// The run symbol (its slot name, as the run's series name it) whose OWN perp this series is: set on each series of
    /// the short form `perp_metrics`, one per symbol, what `OrderBroker::perp_metrics_of` answers; `None` for every
    /// other input.
    pub of_symbol: Option<String>,
}

/// `crate::StrategyEngineConfig::inputs`: the series a run's strategy reads beside its own bars. No series
/// for every strategy that declares none, which is every run before decision 0271.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inputs {
    /// The length of one bar of the run's OWN series, in ms: a bar step's decision is at
    /// `bar.ts + bar_ms`, which its inputs are read as of and its forecasts are stamped at. Read by the
    /// bar lane alone; a tick lane's event is the tick. The harness states it for every bar run, with or
    /// without inputs; `0` (unstated) decides at the open.
    pub bar_ms: i64,
    pub series: Vec<InputSeries>,
}

/// The view an `OrderBrokerSimulator` keeps: each input and how many of its bars had closed by the last
/// advance, and by the run's last event.
#[derive(Default)]
pub(crate) struct InputView {
    inputs: Inputs,
    /// Each input's name, in the series' order.
    names: Vec<String>,
    /// Per mount (one for a plain run), the series each input its strategy declared reads, by its place
    /// (`vike_model::InputId`); `usize::MAX` for a name the view holds no series of ([`Self::set_places`]).
    places: Vec<Vec<usize>>,
    /// Per mount, the series of each run slot's OWN perp ([`InputSeries::of_symbol`]), by the slot; `usize::MAX` for a
    /// slot none was loaded for, and EMPTY for a mount whose strategy declared no short form ([`Self::set_places`]).
    own_perp: Vec<Vec<usize>>,
    closed: Vec<usize>,
    /// How many of each input's perp-metrics rows were seen by the last advance (`ts <= t`).
    seen: Vec<usize>,
    /// How many of each input's bars close by the run's last event ([`InputView::end_at`]); `None` when
    /// the run serves no whole series (`crate::StrategyEngineConfig::input_whole` off).
    whole: Option<Vec<usize>>,
}

impl InputView {
    /// The view of `inputs`, serving each one's whole series when `whole`.
    pub(crate) fn new(mut inputs: Inputs, whole: bool) -> Self {
        for s in &mut inputs.series {
            s.bars.sort_by_key(|b| b.timestamp);
            s.perp_metrics.sort_by_key(|r| r.ts);
        }
        let closed = vec![0; inputs.series.len()];
        let whole = whole.then(|| closed.clone());
        let names = inputs.series.iter().map(|s| s.name.clone()).collect();
        let seen = closed.clone();
        InputView { inputs, names, closed, seen, whole, places: Vec::new(), own_perp: Vec::new() }
    }

    /// Each input's name, in the series' order.
    pub(crate) fn names(&self) -> &[String] {
        &self.names
    }

    /// Each mount's declared inputs (`vike_model::Strategy::inputs`; one list for a plain run), matched to the
    /// view's series by name ONCE, here, when the run is built: a read by place never compares a name. A name several
    /// series carry (the short form's, one series per symbol) is no one series. A mount that declared the short form
    /// gets each of `symbols`' (the run's slots) own perp too, by the slot.
    pub(crate) fn set_places(&mut self, declared: &[Vec<String>], symbols: &[String]) {
        let slot = |name: &String| {
            let mut hits = self.names.iter().enumerate().filter(|(_, n)| *n == name);
            match (hits.next(), hits.next()) {
                (Some((k, _)), None) => k,
                _ => usize::MAX,
            }
        };
        self.places = declared.iter().map(|names| names.iter().map(&slot).collect()).collect();
        let short = vike_model::StoreKindId::PerpMetrics.word();
        let own = |symbol: &String| {
            let of = |s: &InputSeries| s.of_symbol.as_ref() == Some(symbol);
            self.inputs.series.iter().position(of).unwrap_or(usize::MAX)
        };
        self.own_perp = declared
            .iter()
            .map(|names| match names.iter().any(|n| n == short) {
                true => symbols.iter().map(&own).collect(),
                false => Vec::new(),
            })
            .collect();
    }

    /// The series mount `mount`'s input `input` reads, `None` for a place past its declared inputs or a name the
    /// view holds no series of.
    fn slot(&self, mount: usize, input: InputId) -> Option<usize> {
        let k = *self.places.get(mount)?.get(input.index())?;
        (k < self.names.len()).then_some(k)
    }

    /// The close of the run's own bar opened at `bar_timestamp`: where a bar step decides, by the one law
    /// (`vike_marketdata::interval::bar_close`) the live core's bar step reads too.
    pub(crate) fn close_of(&self, bar_timestamp: i64) -> i64 {
        vike_marketdata::interval::bar_close(bar_timestamp, self.inputs.bar_ms)
    }

    /// The run's own bar length ([`Inputs::bar_ms`], `0` unstated): what a close fill's stamp adds to its bar's open
    /// (`vike_marketdata::interval::bar_close`).
    pub(crate) fn bar_ms(&self) -> i64 {
        self.inputs.bar_ms
    }

    /// A trade-count run's step has its OWN width (its close − its open, decision 0315): the bar loop writes it here
    /// after the step's fills (the bar before's close fills read that bar's), so every "open + width" law above reads
    /// the bar's own close.
    #[inline]
    pub(crate) fn set_bar_ms(&mut self, bar_ms: i64) {
        self.inputs.bar_ms = bar_ms;
    }

    /// Move every input to the event at `t`. Never backwards: a `t` earlier than the last is a no-op.
    /// `inline(always)`: the tick loop's clock calls it (`StrategyEngine::tick_clock_to`), as it does
    /// `OrderBrokerSimulator::stamp_drops`; `#[inline]` left it out of line and the loop spilled `self`, F0 tick-sim
    /// +5 instr/quote (2026-12-22).
    #[inline(always)]
    pub(crate) fn advance_to(&mut self, t: i64) {
        for ((s, n), m) in self.inputs.series.iter().zip(&mut self.closed).zip(&mut self.seen) {
            // The one as-of rule, `Bar::closed_at`, which the live mount's view reads too.
            while s.bars.get(*n).is_some_and(|b| b.closed_at(s.interval_ms, t)) {
                *n += 1;
            }
            // A perp-metrics row has no width: seen once `t >= ts` (the live mount's view, the same rule).
            while s.perp_metrics.get(*m).is_some_and(|r| r.ts <= t) {
                *m += 1;
            }
        }
    }

    /// The run's last event is at `t`: each input's whole series is what [`Self::advance_to`] would hold
    /// there. A no-op when the run serves no whole series.
    pub(crate) fn end_at(&mut self, t: i64) {
        let Some(whole) = &mut self.whole else { return };
        for (s, n) in self.inputs.series.iter().zip(whole) {
            *n = s.bars.partition_point(|b| b.closed_at(s.interval_ms, t));
        }
    }

    /// The closed bars of mount `mount`'s input `input`, oldest first: empty before its first bar closes, for a
    /// place past the inputs it declared, or for a name the run loaded no series for.
    pub(crate) fn closed_bars(&self, mount: usize, input: InputId) -> &[Bar] {
        self.slot(mount, input).map_or(&[], |k| &self.inputs.series[k].bars[..self.closed[k]])
    }

    /// The whole series of mount `mount`'s input `input` (the module doc), oldest first: empty where
    /// [`Self::closed_bars`] is, `None` when the run serves no whole series.
    pub(crate) fn whole_bars(&self, mount: usize, input: InputId) -> Option<&[Bar]> {
        let whole = self.whole.as_ref()?;
        Some(self.slot(mount, input).map_or(&[], |k| &self.inputs.series[k].bars[..whole[k]]))
    }

    /// The perp-metrics rows of mount `mount`'s input `input` seen by now, oldest first: empty before its first row,
    /// for a place past the inputs it declared, a name the run loaded no series for, or a bar input.
    pub(crate) fn seen_perp_metrics(&self, mount: usize, input: InputId) -> &[PerpMetric] {
        self.slot(mount, input).map_or(&[], |k| &self.inputs.series[k].perp_metrics[..self.seen[k]])
    }

    /// The rows of run slot `si`'s OWN perp seen by now, oldest first, for mount `mount`: empty when its strategy
    /// declared no short form, for a slot none was loaded for, and before the series' first row.
    pub(crate) fn seen_perp_metrics_of(&self, mount: usize, si: usize) -> &[PerpMetric] {
        match self.own_perp.get(mount).and_then(|slots| slots.get(si)) {
            Some(&k) if k < self.names.len() => &self.inputs.series[k].perp_metrics[..self.seen[k]],
            _ => &[],
        }
    }
}
