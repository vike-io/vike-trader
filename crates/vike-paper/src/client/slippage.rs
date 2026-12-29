//! The adverse move one paper fill pays: the flat fraction, plus the opt-in market-impact model's
//! charge, the slippage table its strategy states (decision 0327) resolved by ONE function
//! (`vike_fills::market_impact::slippage_terms`) and charged by ONE law
//! (`vike_fills::market_impact::fill_slippage`), the one the simulator's fills call
//! (`crates/vike-simulator/src/engine/sim_broker/slippage.rs`'s `slippage_for`), so a paper fill pays what
//! the simulator charges for the same fill and market.
//!
//! - **The lane is the book's** ([`ExecutionClientPaper::impact_charge`]): a fill on a BAR is the bar lane,
//!   where a fill that books MAKER (`OrderResting::books_as_maker`, a combo priced by a limit) supplied
//!   liquidity and pays the flat fraction alone; a fill on a QUOTE is the quote lane, a maker's included
//!   (it crossed the spread), or the book-walk lane when the book walked a book for it, which pays the
//!   permanent term alone. The law holds a limit's fill at its limit, and compares an inverse order with a
//!   series counting the settle coin in that coin (the venue's stored-volume row,
//!   `vike_venues::venue_history_facts::stored_volume_for`, on the bar lane, as the backtest's `volume_unit`).
//! - **A fill on a BAR measures the bars that CLOSED BEFORE it**
//!   (`vike_fills::market_impact::window_stats_before`, the simulator's one rule) over the last
//!   `window + 1` bars of the fill's symbol this book was handed. A context too short or degenerate to
//!   measure (the first bars, a volume-less series) charges the flat fraction alone.
//! - **A fill on a QUOTE (decision 0285's amendment) measures the trade prints before it**
//!   ([`ImpactModelTickWindow`], the simulator's tick-lane window: the last `window` prints of the fill's
//!   symbol, handed in by `ExecutionClient::on_tick_trade_key`), never the bars. No prints yet (a quote-only
//!   feed, the window warming) charges the flat fraction alone, as the simulator's tick lane does: it never
//!   falls back to bars, whose `sigma` and volume are per BAR where the prints' are per PRINT.
//! - **No model, no change**: without one, or for a maker on a bar, the fraction is the `slippage` field itself,
//!   the same `f64` with no arithmetic, so every book built without [`ExecutionClientPaper::with_slippage_terms`]
//!   fills byte for byte as before, and keeps no bar and no print.

use std::collections::VecDeque;
use std::sync::Arc;

use vike_fills::market_impact::{
    ImpactCharge, ImpactLane, ImpactModel, ImpactModelTickWindow, fill_slippage,
    window_stats_before,
};
use vike_marketdata::{Bar, Symbol};
use vike_model::{ContractValue, FillMode, OrderResting};

use super::ExecutionClientPaper;

/// The impact model a paper book charges a fill, the window it measures over, and what it
/// measures: at most `window + 1` bars per symbol, the newest last, and the last `window` trade prints.
/// Each list is one row a symbol, found by a walk of handles: a book holds one symbol and its combo legs, so the
/// walk is a compare or a few where a map hashed every bar and print.
pub(super) struct PaperImpact {
    model: Arc<dyn ImpactModel>,
    window: usize,
    bars: Vec<(Symbol, VecDeque<Bar>)>,
    prints: Vec<(Symbol, ImpactModelTickWindow)>,
}

impl PaperImpact {
    pub(super) fn new(model: Arc<dyn ImpactModel>, window: usize) -> Self {
        PaperImpact { model, window, bars: Vec::new(), prints: Vec::new() }
    }
}

/// `symbol`'s row of `rows`, made by `new` at its first sight.
fn row_of<T>(rows: &mut Vec<(Symbol, T)>, symbol: Symbol, new: impl FnOnce() -> T) -> &mut T {
    let at = match rows.iter().position(|(s, _)| *s == symbol) {
        Some(at) => at,
        None => {
            rows.push((symbol, new()));
            rows.len() - 1
        }
    };
    &mut rows[at].1
}

impl ExecutionClientPaper {
    /// Keep `bar` (of `symbol`) for the impact model's market context, BEFORE the bar judges a fill:
    /// a fill stamped at its open must find it, so the rule leaves out the bar it falls inside and not
    /// the one before. Nothing without a model.
    pub(super) fn keep_bar_for_impact(&mut self, symbol: Symbol, bar: &Bar) {
        let Some(impact) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.impact.as_mut())
        else {
            return;
        };
        let bars = row_of(&mut impact.bars, symbol, VecDeque::new);
        bars.push_back(bar.clone());
        // the bar a fill falls inside is left out, so the window needs one bar more than it measures
        while bars.len() > impact.window + 1 {
            bars.pop_front();
        }
    }

    /// Keep one trade print of `symbol` for a quote fill's market context. It judges no order, so every
    /// fill it can reach comes after it, as the simulator records a print after the fills of its tick.
    /// Nothing without a model.
    pub(super) fn keep_print_for_impact(&mut self, symbol: Symbol, price: f64, size: f64) {
        let Some(impact) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.impact.as_mut())
        else {
            return;
        };
        let window = impact.window;
        let prints =
            row_of(&mut impact.prints, symbol, || ImpactModelTickWindow::with_capacity(window));
        // the simulator's tick lane records the print's size unsigned (`run_ticks`)
        prints.push(price, size.abs());
    }

    /// Whether this book charges an impact model: a cost guard, so a fill without one builds no
    /// charge and pays the `slippage` field itself ([`Self::slippage_for`]'s first answer).
    #[inline]
    pub(super) fn impact_armed(&self) -> bool {
        self.terms.as_ref().is_some_and(|t| t.impact.is_some())
    }

    /// The adverse-move fraction `fill` (of `symbol`, at `ts`) pays by the one law: the `slippage`
    /// field itself without a model, else `vike_fills::market_impact::fill_slippage` over the context
    /// its lane reads, the bars before `ts` on the bar lane and the prints on a quote lane.
    pub(super) fn slippage_for(&mut self, symbol: Symbol, ts: i64, fill: &ImpactCharge) -> f64 {
        let flat = self.slippage;
        let Some(impact) = self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.impact.as_mut())
        else {
            return flat;
        };
        let PaperImpact { model, window, bars, prints } = impact;
        let stats = || match fill.lane {
            ImpactLane::Bar => bars
                .iter_mut()
                .find(|(s, _)| *s == symbol)
                .and_then(|(_, bars)| window_stats_before(bars.make_contiguous(), ts, *window)),
            ImpactLane::Quote | ImpactLane::BookWalk => {
                prints.iter().find(|(s, _)| *s == symbol).and_then(|(_, p)| p.stats())
            }
        };
        fill_slippage(flat, &**model, fill, stats).0
    }

    /// A fill of `order` at `raw_price`, made in `mode`, as the impact law reads it: a fill on a quote
    /// (`FillMode::Tick`) is the quote lane, or the book-walk lane when the book walked a book for it
    /// (`client/book_fill.rs`'s walk with a book handed, the simulator's `L2Book` with a book present);
    /// any other the bar lane. `inverse` is the symbol's inverse unit, compared in the coin on the bar
    /// lane where the venue's candles count it ([`Self::coin_counted`]).
    pub(super) fn impact_charge(
        &self,
        order: &OrderResting,
        (raw_price, mode): (f64, FillMode),
        is_maker: bool,
        inverse: Option<ContractValue>,
    ) -> ImpactCharge {
        let walked = self.terms.as_ref().and_then(|t| t.book.as_ref()).is_some_and(|b| b.walked());
        let lane = match mode {
            FillMode::Tick if walked => ImpactLane::BookWalk,
            FillMode::Tick => ImpactLane::Quote,
            FillMode::Close | FillMode::NextOpen | FillMode::Venue => ImpactLane::Bar,
        };
        ImpactCharge {
            lane,
            is_maker,
            side: order.side,
            size: order.size,
            price: raw_price,
            coin: self.coin_counted(lane, inverse),
            limit: order.fill_limit(),
        }
    }

    /// `inverse` where the series a fill is compared with counts the settle coin: the bar lane of a
    /// venue whose bars count it (`vike_venues::venue_history_facts::VenueStoredVolume::bars_count_the_coin`,
    /// the backtest's `volume_unit` rule); a trade print counts the order's own unit. The impact charge
    /// and the volume cap ([`Self::coin_counted`]'s two readers) compare in it alike.
    pub(super) fn coin_counted(
        &self,
        lane: ImpactLane,
        inverse: Option<ContractValue>,
    ) -> Option<ContractValue> {
        let coin = lane == ImpactLane::Bar
            && vike_venues::venue_history_facts::stored_volume_for(self.venue)
                .bars_count_the_coin(inverse.is_some());
        inverse.filter(|_| coin)
    }
}
