//! The adverse move per fill: flat slippage plus the opt-in impact model's terms (a fraction). The
//! opt-in fixed amount added on top of the price they produce is
//! `vike_fills::broker_sim::adverse_fill_amount`, shared with the paper book.

use super::knobs::FillModelKind;
#[cfg(doc)]
use super::params::StrategyEngineConfig;
use super::state::OrderBrokerSimulator;

impl OrderBrokerSimulator {
    // --- slippage (flat, plus the opt-in size-dependent impact model) ---

    /// The adverse-move fraction to charge one fill of `size` on `symbols[si]` at `ts`, on
    /// `side_sign`, at the RAW `price`, of the order `bound_by` (`None` for a fill no order's limit
    /// bounds), whose limit (`vike_model::OrderResting::fill_limit`) is read only with a model set.
    ///
    /// BYTE-IDENTICAL DEFAULT: with no [`StrategyEngineConfig::impact`] model this returns the
    /// `slippage` field itself — the same `f64`, with no arithmetic performed on it — so every
    /// frozen fill path is bit-for-bit what it was. That is why the `None` arm is an early
    /// return rather than `self.slippage + 0.0`: adding a zero is not the identity on `-0.0`,
    /// and a parity gate is not the place to find that out.
    ///
    /// With a model configured the charge is THE ONE per-fill law the paper book's fills call too,
    /// `vike_fills::market_impact::fill_slippage`: a maker on the bar lane pays the flat fraction
    /// alone, a book walk pays the permanent term alone, an inverse order on a coin-counted series
    /// is compared in the coin, and impact never carries a limit's fill past its limit. What stays
    /// here is the broker's two lane facts, each with its own function: WHICH LANE priced the fill
    /// ([`Self::impact_lane`]) and WHICH SERIES supplies the market context
    /// ([`Self::impact_context`] — the tick window when `run_ticks` armed one, the bar window
    /// otherwise, both free of lookahead).
    ///
    /// A context too short or degenerate to measure (either window returning `None` — the first
    /// bars of a run, the first prints of a replay, a volume-less resampled series, a quote-only
    /// tape) charges the flat slippage alone rather than guessing.
    ///
    /// UNBOUNDED ABOVE for a fill no limit bounds, deliberately. The sum returned here can exceed
    /// 1.0 — `impact_fraction` is bounded below (a cost is never negative) but never above — which
    /// on a SELL used to invert the fill price. That floor is applied one layer down, at
    /// [`vike_fills::broker_sim::adverse_fill_price`], the single site every producer of a slippage
    /// number funnels through — so the cash pre-check, the vector kernel and the paper exchange are
    /// bounded by the same floor. See that module's docs, and [`Self::slippage_saturations`] for the
    /// diagnostic.
    ///
    /// Returns the slippage fraction AND whether an impact charge was SKIPPED for want of a market
    /// context — the second half exists because that skip is otherwise invisible, and a caller that
    /// can count ([`Self::apply_fill`] holds `&mut self`) must be able to see it without respelling
    /// the condition. The `bool` is `true` ONLY for "configured, and could not be priced": a run
    /// with no impact model at all reports `false`, because nothing was skipped.
    ///
    /// The model compares the size with the window's volume in the unit that series counts: the size
    /// itself, or the coin it is worth at the raw fill `price` where the series counts the settle coin
    /// ([`StrategyEngineConfig::coin_volume`], deribit's inverse candles).
    ///
    /// The run's model is decided once, at construction: a run without one pays this one compare
    /// per fill, and the charge is [`Self::slippage_impact`], out of line (F0 2026-12-22: one body,
    /// its frame cost every fill of every run +9 instructions, sim +0.47/bar).
    #[inline]
    pub(crate) fn slippage_for(
        &self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        ts: i64,
        is_maker: bool,
        bound_by: Option<&vike_model::OrderResting>,
    ) -> (f64, bool) {
        if self.impact.is_none() {
            return (self.slippage, false);
        }
        self.slippage_impact(si, side_sign, size, price, ts, is_maker, bound_by)
    }

    /// [`Self::slippage_for`] with a model set: the fill as the one law reads it, charged by it.
    #[cold]
    #[inline(never)]
    fn slippage_impact(
        &self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        ts: i64,
        is_maker: bool,
        bound_by: Option<&vike_model::OrderResting>,
    ) -> (f64, bool) {
        let Some(model) = self.impact.as_deref() else {
            return (self.slippage, false);
        };
        let fill = vike_fills::market_impact::ImpactCharge {
            lane: self.impact_lane(si),
            is_maker,
            side: side_sign,
            size,
            price,
            coin: self.coin_volume_by_si[si].then(|| self.value_of_index(si)),
            limit: bound_by.and_then(vike_model::OrderResting::fill_limit),
        };
        vike_fills::market_impact::fill_slippage(self.slippage, model, &fill, || {
            self.impact_context(si, ts)
        })
    }

    /// The market context [`Self::slippage_for`] prices one fill against — measured off whichever
    /// series this lane actually has.
    ///
    /// TICK LANE FIRST, and only because `run_ticks` armed it: `impact_ticks` is EMPTY everywhere
    /// else, so the `Vec::get` misses and the bar read below is the frozen line, character for
    /// character. The tick window carries no `ts` argument because it cannot need one — it holds
    /// the prints that have ALREADY been folded, and `run_ticks` records each print after every
    /// fill site that tick reaches (`fill_pending_tick` AND `check_liquidation_tick`), so the
    /// lookahead discipline is enforced by WHEN the window is written rather than by a cutoff
    /// applied when it is read.
    ///
    /// ⚠ **That first branch is a SHORT-CIRCUIT and not a fallback, deliberately.** A tick replay
    /// CAN carry a real per-symbol bar series — `TickReplayConfig::seed_bar_interval_ms` (exposed
    /// as `ProfileBacktestRun::seed_bar_interval_ms`) builds one for exactly this lane — and once a window
    /// is armed that series is ignored even while the window is still warming up and measuring
    /// `None`. Falling back to it would be strictly worse than charging nothing: `sigma` and
    /// `average_volume` are PER-PERIOD quantities, so the bar read and the print read answer in
    /// different units by a factor of the tape's print rate, and a fallback would price a run's
    /// first fills in bar units and its later ones in print units with nothing in the output
    /// saying which. One lane, one unit; [`Self::impact_prints`] is how an operator sees that the
    /// window is warming rather than that the model is off.
    ///
    /// BAR LANE otherwise, unchanged: the last `impact_window` bars of this symbol that CLOSED
    /// BEFORE `ts` — the bar `ts` falls INSIDE is excluded, because its own close and volume are
    /// not knowable at the moment the order prices, and its volume would in part be this very
    /// order. [`vike_fills::market_impact::window_stats_before`] is that rule, ONE copy shared
    /// with the calibration from real fills (`partition_point(|b| b.ts <= ts) - 1`, which also
    /// holds on the granular sub-bar lane, where `dispatch_fill` is called with `sub.ts`, strictly
    /// INSIDE the coarse bar).
    fn impact_context(
        &self,
        si: usize,
        ts: i64,
    ) -> Option<vike_fills::market_impact::ImpactModelMarketStatistics> {
        if let Some(window) = self.impact_ticks.get(si) {
            return window.stats();
        }
        vike_fills::market_impact::window_stats_before(&self.bars[si], ts, self.impact_window)
    }

    /// The LANE whose price law priced a fill on `symbols[si]`
    /// ([`vike_fills::market_impact::ImpactLane`]): what of the model it already paid, and whether
    /// a maker there supplied liquidity.
    ///
    /// - **Bar** on [`FillModelKind::Bar`]: `vike_model::order_fill_price`'s `Limit` arm returns
    ///   `price.min(bar.open)` for a buy, at-or-better than the limit, reached because the market
    ///   came to a resting order. That IS a supplied-liquidity fill, so a maker is EXEMPT there,
    ///   byte-identical to the frozen path.
    /// - **Book walk** on [`FillModelKind::L2Book`] with a book actually present for this symbol:
    ///   the walk consumed real displayed depth for the order's own size, which IS the temporary
    ///   concession, so only the permanent footprint is charged (the replayed book is a recording
    ///   that never saw the order).
    /// - **Quote** otherwise: [`vike_fills::fill_model::FillModelTick`] fills a buy limit only when
    ///   `ask <= price`, AT THE ASK, for ANY size, which crossed the spread; and an `L2Book` run on a
    ///   symbol with no book degrades to that tier, where nothing walked anything. A maker pays here
    ///   too: `is_maker` is set from the order KIND (`crates/vike-simulator/src/engine.rs`'s
    ///   `dispatch_fill`), which the FEE side needs and which says nothing about aggressiveness, and
    ///   exempting the replay lanes made the whole charge AVOIDABLE by respelling a taker as a
    ///   marketable limit. The limit then holds the charge (`crate::impact`'s module docs).
    ///
    /// The book test is deliberately the SAME pair [`Self::fill_price_for`] dispatches on, read off
    /// broker state rather than passed in.
    ///
    /// ⚠ **It is a per-EVENT book-presence test, not a per-FILL "was this price a walk" test, and
    /// on one path those differ.** Every taker fill funnels through [`Self::apply_fill`], including
    /// the FORCED closes `StrategyEngine::check_liquidation_tick` books at the adverse print or the
    /// last mark — prices that never touched [`Self::fill_price_for`] and walked nothing. On an
    /// `L2Book` replay with a book present those are charged as a walk, the permanent term alone,
    /// and are therefore UNDER-charged, which is the wrong direction on exactly the fills where
    /// flattering a backtest matters most. Closing it means carrying the lane down from the site
    /// that produced the price rather than re-deriving it from broker state, which is a signature
    /// change across every `apply_fill` caller; it is declared here rather than assumed away, and it
    /// is bounded — the miss is the temporary term of a liquidation on a book-bearing L2 tape.
    ///
    /// ⚠ Keyed on the FILL MODEL rather than on which loop is running, because that is the thing
    /// that chose the price law. The one configuration where the two disagree is a hand-built
    /// `StrategyEngineConfig` running the BAR loop with `FillModelKind::Tick` over CONSOLIDATED bars
    /// (`high != low`), where `FillModelTick` delegates back to the bar law and a limit can fill
    /// passively yet be charged here. `crates/vike-backtest/src/run/dispatch.rs`'s `run_backtest`
    /// sets `fill_model` on its TICK arm alone, so no profile can reach that configuration, and
    /// the error runs pessimistic.
    fn impact_lane(&self, si: usize) -> vike_fills::market_impact::ImpactLane {
        match self.fill_model {
            FillModelKind::Bar => vike_fills::market_impact::ImpactLane::Bar,
            FillModelKind::L2Book if self.book_at(si).is_some() => {
                vike_fills::market_impact::ImpactLane::BookWalk
            }
            FillModelKind::L2Book | FillModelKind::Tick => {
                vike_fills::market_impact::ImpactLane::Quote
            }
        }
    }
}
