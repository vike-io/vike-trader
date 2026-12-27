//! Queue-position models for resting maker LIMIT orders on the tick/book replay path.
//!
//! The frozen crossing model fills a resting limit the instant price touches it — as if the
//! order were always FIRST in the queue (see `StrategyEngine::fill_tagged`'s documented
//! limits). That over-fills makers: on a real venue an order at price P fills only after the
//! resting size AHEAD of it at P is consumed by trades. This module supplies that missing
//! queue-position estimate — an independent reimplementation of the mechanism popularized by
//! hftbacktest's queue models (no code taken from it).
//!
//! It lives here, below both, so the paper book uses the same models: the simulator (`vike-simulator`)
//! and, opted in, the paper book (`vike_paper`'s `client/book_fill.rs`) drive it through the one
//! [`queue_gate`]; the engine names below are the simulator's.
//!
//! OPT-IN AND REPLAY-ONLY: activated by `StrategyEngineConfig::queue_model = Some(kind)`; `None`
//! (the default) leaves every existing path byte-identical. When active it gates ONLY the
//! `run_ticks` tick/book replay lanes (resting pending limits + the maker law's quotes);
//! the bar path (`StrategyEngine::run`) never consults it.
//!
//! Composition rule (enforced by the engine wire-in, `engine.rs`):
//! - the EXISTING fill model still decides the price condition (limit crossed / touched);
//! - a STRICT price cross (trade or quote trades THROUGH the level) fills in full — everyone
//!   at the level, including the queue ahead, was consumed;
//! - a TOUCH (event exactly at the order's price) is queue-gated: a trade at P first consumes
//!   the estimated front, and only its EXCESS beyond the front fills the order (partial fills);
//!   a quote touch fills only once the front is already cleared;
//! - recorded L2 `L2BookUpdate`s drive `on_depth_change` at each tracked level, so cancellations
//!   ahead of the order shorten (or, for the probabilistic model, statistically shorten) the
//!   wait — exactly the depth-consumption channel the crossing model ignored.

use indexmap::IndexMap;
use vike_marketdata::{L2Book, TickQuote};

/// One resting order's queue estimate at its price level.
///
/// `front_quantity` is the estimated resting qty AHEAD of the order (our simulated order itself is
/// never part of the market book). `cum_trade_quantity` accumulates trade qty already applied to
/// `front_quantity` so a later observed depth DECREASE at the level is not double-counted (the
/// venue's book update reflecting those same trades arrives after the trade prints). Only
/// [`QueueModelProbability`] consumes it; it is cleared once the echo is either netted out by a
/// decrease or SUPERSEDED by an increase (a level that grew past its pre-trade size has
/// demonstrably already absorbed the print — see [`QueueModelProbability::on_depth_change`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueueState {
    pub front_quantity: f64,
    pub cum_trade_quantity: f64,
}

impl QueueState {
    pub fn new(front_quantity: f64) -> Self {
        QueueState { front_quantity: front_quantity.max(0.0), cum_trade_quantity: 0.0 }
    }
}

/// The queue-position estimator seam. All verbs are pure f64 state folds — no I/O, no clock.
pub trait QueueModel {
    /// A new resting order joins the BACK of the level: everything currently resting
    /// (`price_level_quantity`) is ahead of it.
    fn on_new_order(&self, price_level_quantity: f64) -> QueueState {
        QueueState::new(price_level_quantity)
    }

    /// A trade printed at the order's price: it consumed liquidity from the FRONT of the level
    /// (clamped at zero), and the whole print is booked into `cum_trade_quantity` for the depth echo.
    fn on_trade(&self, st: &mut QueueState, trade_quantity: f64) {
        st.front_quantity = (st.front_quantity - trade_quantity).max(0.0);
        st.cum_trade_quantity += trade_quantity;
    }

    /// The observed resting qty at the order's price changed `old_quantity` → `new_qty` (a recorded
    /// L2 book update). Increases join the back (front unchanged); decreases are attributed
    /// front-vs-back per the model, after netting out `cum_trade_quantity` already applied.
    fn on_depth_change(&self, st: &mut QueueState, old_quantity: f64, new_qty: f64);

    /// Nothing left ahead — the order is at the front of the queue.
    fn is_front_cleared(&self, st: &QueueState) -> bool {
        st.front_quantity <= 0.0
    }
}

/// Conservative (risk-averse) estimator: the front shrinks ONLY on hard evidence — trades at
/// the order's price, or the level itself shrinking below the current front estimate (a depth
/// decrease can never leave more ahead of us than the whole level). Cancellations behind the
/// order are never credited to the front, so this is the pessimistic (slowest-fill) bound.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueueModelRiskAverse;

impl QueueModel for QueueModelRiskAverse {
    fn on_depth_change(&self, st: &mut QueueState, _old_quantity: f64, new_qty: f64) {
        // front ≤ level qty always; decreases clamp, increases are a no-op via min().
        st.front_quantity = st.front_quantity.min(new_qty.max(0.0));
    }
}

/// The pluggable decrease-attribution weight `f(x)` for [`QueueModelProbability`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QueueModelProbabilityFunction {
    /// `f(x) = x^n` — n = 1 splits a decrease pro-rata by size; larger n biases the
    /// attribution toward the (usually larger) back of the queue.
    Power(f64),
    /// `f(x) = ln(1 + x)` — a sub-linear weight (large backs saturate).
    Log,
}

impl QueueModelProbabilityFunction {
    /// ⚠ `libm::pow`/`libm::log`, never `x.powf(n)`/`(…).ln()`. IEEE 754 requires `+ - * /` and
    /// `sqrt` correctly rounded and requires NOTHING of `pow`/`log`, so the method spellings call
    /// the PLATFORM's libm — MSVC's CRT on the Windows dev box, glibc on the the CI box Linux boxes —
    /// and the two disagree in the last bit. What that decides here is a FILL: `f` weights the
    /// front-vs-back attribution of a depth decrease, so it moves the estimated queue ahead of a
    /// resting maker, so it moves whether a trade's excess reaches the order at all. A backtest can
    /// fill on one box and not on the other.
    /// `docs/decisions/0032-transcendentals-come-from-the-libm-crate-not-the-platform.md` is the
    /// accepted verdict and carries the measurement.
    ///
    /// ⚠ Read the exposure honestly, because the arms differ. That record's rule is to classify a
    /// power by its BASE, and `x` here is a runtime `f64` queue quantity — the worst case. But the
    /// DEFAULT configuration escapes it: the bare `"prob_power"` profile spelling parses to
    /// `Power(1.0)` (`crates/vike-backtest/src/run/profile/exchange_config.rs`'s `QueueModelKind`),
    /// and `pow(x, 1.0)` returns `x` itself. ⚠ Stated from the SOURCE rather than from the
    /// standard, because the standard does not actually say it — C99 Annex F's `pow` special-case
    /// list covers `pow(1, y)` and `pow(x, ±0)` and has no `pow(x, 1)` row at all. What does say
    /// it is the implementation this crate now calls: `libm`'s `pow` takes a `y is +-1` branch that
    /// returns `x` unchanged for every non-NaN base, ahead of any arithmetic. So the UNCONDITIONAL
    /// divergence is the [`QueueModelProbabilityFunction::Log`] arm (`"prob_log"`), plus `"prob_power:N"` for any
    /// `N != 1`. That is not a reason to leave the `Power` arm alone: `N` is an operator-supplied
    /// exponent, one profile line away from being anything, and a site that is portable only for
    /// one value of its parameter is portable by accident, not by design.
    fn f(&self, x: f64) -> f64 {
        match self {
            QueueModelProbabilityFunction::Power(n) => libm::pow(x, *n),
            QueueModelProbabilityFunction::Log => libm::log(1.0 + x),
        }
    }
}

/// Probabilistic estimator: a NET depth decrease `chg` at the order's price (observed decrease
/// minus `cum_trade_quantity` already applied by trades) is split between the queue ahead (front)
/// and behind (back) of the order by `prob = f(back) / (f(back) + f(front))` — the probability
/// the cancellation came from BEHIND. The front estimate becomes
/// `front − (1 − prob)·chg + min(back − prob·chg, 0)` (the last term folds back-overflow —
/// change the back could not have supplied — into the front), clamped to `[0, new_level_qty]`.
#[derive(Debug, Clone, Copy)]
pub struct QueueModelProbability {
    pub function: QueueModelProbabilityFunction,
}

impl QueueModelProbability {
    pub fn power(n: f64) -> Self {
        QueueModelProbability { function: QueueModelProbabilityFunction::Power(n) }
    }

    pub fn log() -> Self {
        QueueModelProbability { function: QueueModelProbabilityFunction::Log }
    }
}

impl QueueModel for QueueModelProbability {
    fn on_depth_change(&self, st: &mut QueueState, old_quantity: f64, new_qty: f64) {
        let new_qty = new_qty.max(0.0);
        if new_qty > old_quantity {
            // The level GREW past its pre-event size: any pending trade echo has already been
            // absorbed by the book (an update can only report the level's net state), so a
            // retained `cum_trade_quantity` would wrongly excuse a LATER, unrelated cancellation
            // from front attribution. Drop it — the echo is superseded.
            st.cum_trade_quantity = 0.0;
        }
        if new_qty < old_quantity {
            let chg = old_quantity - new_qty;
            // Net out trades already applied to the front so the book echo of those trades
            // is not double-counted; the remainder of the decrease is cancellations.
            let chg_net = chg - st.cum_trade_quantity;
            st.cum_trade_quantity = (st.cum_trade_quantity - chg).max(0.0);
            if chg_net > 0.0 {
                let front = st.front_quantity;
                let back = (old_quantity - front).max(0.0);
                let (fb, ff) = (self.function.f(back), self.function.f(front));
                let denominator = fb + ff;
                // Empty level both sides → nothing ahead; attribute the change to the back.
                let prob = if denominator > 0.0 { fb / denominator } else { 1.0 };
                let est_front = front - (1.0 - prob) * chg_net + (back - prob * chg_net).min(0.0);
                st.front_quantity = est_front.clamp(0.0, new_qty);
                return;
            }
        }
        // Increase (joins the back) or a fully-trade-explained decrease: the front still can
        // never exceed the level.
        st.front_quantity = st.front_quantity.min(new_qty);
    }
}

/// The `StrategyEngineConfig` selector — which queue model gates resting-limit fills in tick replay.
/// `Copy` so `StrategyEngineConfig` construction sites stay `..Default::default()`-friendly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QueueModelKind {
    /// [`QueueModelRiskAverse`] — the conservative bound.
    RiskAverse,
    /// [`QueueModelProbability`] with `f(x) = x^n`.
    ProbPower(f64),
    /// [`QueueModelProbability`] with `f(x) = ln(1 + x)`.
    ProbLog,
}

impl QueueModelKind {
    /// Build the concrete model once (the tracker holds it for the whole replay). `Send`: the paper book that holds
    /// a tracker moves into the core thread.
    pub fn build(&self) -> Box<dyn QueueModel + Send> {
        match self {
            QueueModelKind::RiskAverse => Box::new(QueueModelRiskAverse),
            QueueModelKind::ProbPower(n) => Box::new(QueueModelProbability::power(*n)),
            QueueModelKind::ProbLog => Box::new(QueueModelProbability::log()),
        }
    }
}

/// The `[exchange] queue_model` word as the model it names (decision 0327: the word's grammar is
/// `vike_model::ProfileExchange::queue_model_word`, one for the backtest and the paper book).
impl From<vike_model::ProfileExchangeQueueModel> for QueueModelKind {
    fn from(word: vike_model::ProfileExchangeQueueModel) -> Self {
        match word {
            vike_model::ProfileExchangeQueueModel::RiskAverse => QueueModelKind::RiskAverse,
            vike_model::ProfileExchangeQueueModel::ProbPower(n) => QueueModelKind::ProbPower(n),
            vike_model::ProfileExchangeQueueModel::ProbLog => QueueModelKind::ProbLog,
        }
    }
}

/// Whether `order` waits in a queue when a queue model is on: a LIMIT (or limit-close) with its price. Every other
/// kind is a taker and crosses the book, so it never rests in one. ONE rule for the simulator's queued lane and the
/// paper book's.
#[must_use]
pub fn queues(order: &vike_model::OrderResting) -> bool {
    matches!(order.kind, vike_model::OrderKind::Limit | vike_model::OrderKind::LimitClose)
        && order.price.is_some()
}

/// The event a queue gate judges a resting limit against: a trade print (its price and size) or a quote (its bid and
/// ask). A book update fills nothing: it moves the queue through [`QueueTracker::apply_depth`] instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QueueTick {
    Trade { price: f64, size: f64 },
    Quote { bid: f64, ask: f64 },
}

/// One resting limit's queue verdict against one price-triggering tick ([`queue_gate`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QueueVerdict {
    /// stays resting — front not cleared and no crossing evidence
    Rest,
    /// fills in full at the fill model's price
    Fill,
    /// fills exactly this qty (the trade's excess beyond the front); the remainder keeps resting
    Partial(f64),
}

/// **The queue gate** for one resting limit at `price` (side `side`, remaining `size`) against the RAW tick, asked
/// AFTER the fill model already said the price condition holds: it composes on top of the price law, never replaces
/// it. ONE law for the simulator's queued lane (`vike_simulator`'s `engine/queued.rs`) and the paper book
/// (`vike_paper`'s `client/book_fill.rs`):
/// - a STRICT price cross (traded/quoted THROUGH the level) fills in full — the whole level, queue ahead included, was
///   consumed;
/// - a trade AT the price consumes the front first; only its excess fills (partially);
/// - a quote touch fills only once the front is already cleared (no trade proof otherwise).
///
/// Simplifications (documented, deliberate): trades are not filtered by aggressor side (`is_buyer_maker` is a future
/// refinement), and simulated orders never consume each other's queue (each order is gated independently — the
/// standard shadow-order convention).
pub fn queue_gate(
    model: &dyn QueueModel,
    st: &mut QueueState,
    tick: QueueTick,
    side: i32,
    price: f64,
    size: f64,
) -> QueueVerdict {
    let buy = side > 0;
    match tick {
        QueueTick::Trade { price: traded, size: printed } => {
            let cross = if buy { traded < price } else { traded > price };
            if cross {
                return QueueVerdict::Fill;
            }
            // triggered but not crossed → the trade printed exactly AT `price`
            let ahead = st.front_quantity;
            model.on_trade(st, printed);
            let fillable = (printed - ahead).max(0.0);
            if fillable >= size {
                QueueVerdict::Fill
            } else if fillable > 0.0 {
                QueueVerdict::Partial(fillable)
            } else {
                QueueVerdict::Rest
            }
        }
        QueueTick::Quote { bid, ask } => {
            let cross = if buy { ask < price } else { bid > price };
            if cross || model.is_front_cleared(st) {
                QueueVerdict::Fill
            } else {
                QueueVerdict::Rest
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Engine-side tracker (the wire-in state): the simulator's tick replay drives it.
// ---------------------------------------------------------------------------------------------

/// One resting order's queue entry: the level it was seeded at + the running estimate + the
/// engine-local identity (`OrderResting::qid`) it was
/// seeded FOR. Any of the three changing means the resting order is a DIFFERENT order — it
/// re-seeds at the back of its level rather than inheriting a priority it never earned.
pub struct QueueTrackerOrder {
    pub side: i32,
    pub price_bits: u64,
    pub qid: u64,
    pub state: QueueState,
}

impl QueueTrackerOrder {
    /// Does this entry still describe the same resting order at the same level?
    pub fn matches(&self, side: i32, price_bits: u64, qid: u64) -> bool {
        self.side == side && self.price_bits == price_bits && self.qid == qid
    }
}

/// Per-symbol queue bookkeeping.
///
/// BOTH lanes are keyed by REAL per-order identity, never by a `(side, price)` fingerprint:
/// a resting order's state is keyed by its `OrderResting::qid` (stamped once, monotonically,
/// when the queued pass first sees it), a quote's by the id it was placed under WITH its current `qid`
/// checked on every sync. That is what makes the classic maker re-quote — `cancel_all` (or
/// `cancel`) followed by a re-submit at the SAME price — correctly re-seed at the back
/// of the level: the replacement is a fresh `OrderResting`, so it carries a fresh identity and
/// cannot adopt the canceled order's advanced front estimate. States whose order is gone are
/// dropped by the next pass's rebuild. `IndexMap` for deterministic iteration.
#[derive(Default)]
pub struct QueueTrackerSymbol {
    /// qid → the order's queue entry
    pub pending: IndexMap<u64, QueueTrackerOrder>,
    /// the maker law's quotes: the key each was placed under (`OrderBrokerSimulator::key_of`) → its entry
    pub quotes: IndexMap<vike_model::OrderStrategyId, QueueTrackerOrder>,
    /// last L1 quote `(bid, bid_size, ask, ask_size)` — the seed fallback when no book exists
    pub last_quote: Option<(f64, f64, f64, f64)>,
    /// tick size of the most recent book seen for this symbol — the grid the bookless quote
    /// seed quantizes to (see [`QueueTracker::seed`]). `None` until any book arrives.
    pub tick_size: Option<f64>,
}

/// The replay-scoped queue engine: ONE model + per-symbol state. Built by `StrategyEngine::new`
/// when `StrategyEngineConfig::queue_model` is `Some`; absent otherwise (the byte-identical default).
pub struct QueueTracker {
    pub model: Box<dyn QueueModel + Send>,
    /// seed depth when neither the replayed book nor a matching L1 quote knows the level qty
    pub seed_depth: f64,
    /// Minimum-hold floor (ms): a position-reducing fill is deferred until this long after the
    /// position opened (`0` = off). See `vike_simulator::StrategyEngineConfig::queue_min_hold_ms`.
    pub min_hold_ms: i64,
    pub symbol: Vec<QueueTrackerSymbol>,
}

/// Do two prices name the SAME resting level? With a known tick grid this is the book's own
/// rule (quantize with round-half-to-even, compare tick indices) so a strategy price computed
/// arithmetically — `mid − k·tick` accumulating an ulp — still matches the level it sits on.
/// Without a grid (a purely quote-driven replay that never carried a book) fall back to a
/// few-ulp relative epsilon, which absorbs the same drift without merging distinct ticks.
pub fn same_level(a: f64, b: f64, tick_size: Option<f64>) -> bool {
    match tick_size {
        Some(t) if t > 0.0 => (a / t).round_ties_even() == (b / t).round_ties_even(),
        _ => a == b || (a - b).abs() <= a.abs().max(b.abs()) * 1e-9,
    }
}

/// Observed resting qty at `price` on the order's own side (`side > 0` rests on bids).
pub fn level_quantity(book: Option<&L2Book>, side: i32, price: f64) -> Option<f64> {
    book.map(|b| if side > 0 { b.bid_quantity_at(price) } else { b.ask_quantity_at(price) })
}

impl QueueTrackerSymbol {
    /// Seed one new order's queue state from THIS symbol's view: the replayed book's level qty
    /// at its price → the matching side of the last L1 quote (tick-grid compare, see
    /// [`same_level`]) → `seed_depth`. Split out of [`QueueTracker::seed`] so a caller that
    /// already holds `&mut QueueTrackerSymbol` (the maker lane's mid-pass re-seed) can reach it without
    /// re-borrowing the whole tracker.
    pub fn seed_with(
        &self,
        model: &dyn QueueModel,
        seed_depth: f64,
        side: i32,
        price: f64,
        book: Option<&L2Book>,
    ) -> QueueState {
        let depth = match level_quantity(book, side, price) {
            Some(q) => q,
            None => {
                let tick = book.map(|b| b.tick_size).or(self.tick_size);
                match self.last_quote {
                    Some((bid, bid_sz, _, _)) if side > 0 && same_level(bid, price, tick) => bid_sz,
                    Some((_, _, ask, ask_sz)) if side < 0 && same_level(ask, price, tick) => ask_sz,
                    _ => seed_depth,
                }
            }
        };
        model.on_new_order(depth)
    }

    /// [`Self::seed_with`] wrapped as a whole entry for `qid` at `price`.
    pub fn new_entry_with(
        &self,
        model: &dyn QueueModel,
        seed_depth: f64,
        side: i32,
        price: f64,
        qid: u64,
        book: Option<&L2Book>,
    ) -> QueueTrackerOrder {
        QueueTrackerOrder {
            side,
            price_bits: price.to_bits(),
            qid,
            state: self.seed_with(model, seed_depth, side, price, book),
        }
    }

    /// **The queue entry of the resting order `qid`** (side `side`, at `price`) for a pass that judges it: its estimate
    /// KEPT while it still names this order at this level ([`QueueTrackerOrder::matches`]), else a fresh one at the back
    /// of its level ([`Self::new_entry_with`]) filed in its place (a new order last). ONE rule for the paper book's
    /// `queue_judge`; the simulator's copies (`vike_simulator`'s `fill_pending_tick_queued` and `fill_tagged_queued`)
    /// wait for their move.
    pub fn entry_for(
        &mut self,
        model: &dyn QueueModel,
        seed_depth: f64,
        side: i32,
        price: f64,
        qid: u64,
        book: Option<&L2Book>,
    ) -> &mut QueueTrackerOrder {
        let at = match self.pending.get_index_of(&qid) {
            Some(at) if self.pending[at].matches(side, price.to_bits(), qid) => at,
            _ => {
                let fresh = self.new_entry_with(model, seed_depth, side, price, qid, book);
                self.pending.insert_full(qid, fresh).0
            }
        };
        &mut self.pending[at]
    }
}

impl QueueTracker {
    pub fn new(kind: QueueModelKind, seed_depth: f64, min_hold_ms: i64, n_symbol: usize) -> Self {
        QueueTracker {
            model: kind.build(),
            seed_depth,
            min_hold_ms,
            symbol: (0..n_symbol).map(|_| QueueTrackerSymbol::default()).collect(),
        }
    }

    /// Remember the freshest L1 quote (the bookless seed fallback).
    pub fn note_quote(&mut self, si: usize, q: &TickQuote) {
        self.symbol[si].last_quote = Some((q.bid, q.bid_size, q.ask, q.ask_size));
    }

    /// Seed a new order's queue state: book level qty at its price → the matching side/price of
    /// the last L1 quote → the configured `seed_depth`. The quote match is a TICK-GRID compare
    /// (see [`same_level`]), not bit-exact equality, so an ulp-drifted strategy price still
    /// seeds from the quote size instead of silently falling through to `seed_depth`.
    pub fn seed(&self, si: usize, side: i32, price: f64, book: Option<&L2Book>) -> QueueState {
        self.symbol[si].seed_with(self.model.as_ref(), self.seed_depth, side, price, book)
    }

    /// Snapshot the tracked levels' resting qty BEFORE a book event is applied (the `old_quantity`
    /// side of `on_depth_change`); `None` per level when no valid book exists yet.
    pub fn pre_depth(&self, si: usize, book: Option<&L2Book>) -> IndexMap<(i32, u64), Option<f64>> {
        let sq = &self.symbol[si];
        let mut m: IndexMap<(i32, u64), Option<f64>> = IndexMap::new();
        for oq in sq.pending.values().chain(sq.quotes.values()) {
            m.entry((oq.side, oq.price_bits))
                .or_insert_with(|| level_quantity(book, oq.side, f64::from_bits(oq.price_bits)));
        }
        m
    }

    /// Fold one applied book event into every tracked state: `old` from [`Self::pre_depth`],
    /// `new` from the post-apply book. A dropped book (`None` — gap/§B marker) leaves states
    /// untouched (no information); an unknown `old` with a known `new` applies the conservative
    /// clamp `front = min(front, new)` (a fresh anchor after a gap can only bound the front).
    pub fn apply_depth(
        &mut self,
        si: usize,
        pre: &IndexMap<(i32, u64), Option<f64>>,
        book: Option<&L2Book>,
    ) {
        let Some(book) = book else { return };
        let model = &self.model;
        let sq = &mut self.symbol[si];
        // remember the grid: it is what the bookless quote seed quantizes to after a book drop
        sq.tick_size = Some(book.tick_size);
        for oq in sq.pending.values_mut().chain(sq.quotes.values_mut()) {
            let new =
                level_quantity(Some(book), oq.side, f64::from_bits(oq.price_bits)).unwrap_or(0.0);
            let old = pre.get(&(oq.side, oq.price_bits)).copied().flatten();
            match old {
                Some(old) if old != new => model.on_depth_change(&mut oq.state, old, new),
                Some(_) => {}
                None => oq.state.front_quantity = oq.state.front_quantity.min(new.max(0.0)),
            }
        }
    }

    /// Sync the quotes' side-table to the quotes resting before a maker fill pass. A quote
    /// keeps its accumulated queue state ONLY when side, price AND identity (`qid`) all still
    /// match; anything else re-seeds at the back of its level. That covers every way its id can
    /// name a resting order DIFFERENT from the one the state was built for:
    /// - a re-price (`modify` with a new price) — priority is forfeited on a real venue;
    /// - a `modify` qty INCREASE, which real venues treat as a new order at the back
    ///   (`OrderBrokerSimulator::modify_queue_id` gives it a new `qid` for exactly this reason; a modify-DOWN
    ///   keeps both the identity and the priority, as venues do).
    ///
    /// A `cancel` + re-place at the same price that makers re-quote with is a NEW id, so it starts at the back.
    /// `live` is `(key, side, price, qid)` in book order.
    pub fn sync_quotes(
        &mut self,
        si: usize,
        live: &[(vike_model::OrderStrategyId, i32, f64, u64)],
        book: Option<&L2Book>,
    ) {
        let mut old = std::mem::take(&mut self.symbol[si].quotes);
        let mut next = IndexMap::with_capacity(live.len());
        for &(key, side, price, qid) in live {
            let pbits = price.to_bits();
            let entry = match old.shift_remove(&key) {
                Some(oq) if oq.matches(side, pbits, qid) => oq,
                _ => self.new_entry(si, side, price, qid, book),
            };
            next.insert(key, entry);
        }
        self.symbol[si].quotes = next;
    }

    /// A fresh entry for an order joining the BACK of its level.
    pub fn new_entry(
        &self,
        si: usize,
        side: i32,
        price: f64,
        qid: u64,
        book: Option<&L2Book>,
    ) -> QueueTrackerOrder {
        QueueTrackerOrder {
            side,
            price_bits: price.to_bits(),
            qid,
            state: self.seed(si, side, price, book),
        }
    }
}

#[path = "queue_model_tests.rs"]
#[cfg(test)]
mod queue_model_tests;
