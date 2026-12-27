//! The simulator's in-bar rules the paper book applies (decision 0327): today the PATH WALK
//! (`vike_model::InBarRules::path_walk`, [`ExecutionClientPaper::with_path_walk`]). A bar of the bar clock is judged
//! on its four stretches in turn (`vike_fills::bar_walk::walk_of`, the simulator's own walk: the open, the nearer
//! extreme, the farther extreme, the close), each stamped with the bar's time, carrying its volume (the volume cap
//! reads each stretch's, as the simulator's granular lane does) and keeping the bar's symbol; with quote sides each
//! side's bar is walked so too, stretch for stretch. The resting orders therefore fill in the order the path reaches
//! them, where the one bar's pass resolves them adverse-first, and `crates/vike-simulator/tests/r7_gate.rs` holds the
//! two equal under the rule.
//!
//! ⚠ **Declared residual:** orders that trigger on ONE stretch together are resolved by this book's pass law
//! (`judge`'s adverse-first resolution with the bracket cap), where the simulator's walk dispatches them in its
//! book's order. A stretch is a straight move, so the two legs of one exit (a stop below, a target above) never
//! trigger on one; two orders of one side can, and their fills may then come in another order. The other in-bar
//! rules are the simulator's alone: the daemon refuses them by name (`vike_model::PAPER_EXCHANGE_KEYS`). A quote
//! and a close (`fill_at_close`) are one price each, walked by nothing.

use vike_marketdata::{Bar, BarSides};
use vike_model::FillMode;

use super::ExecutionClientPaper;

impl ExecutionClientPaper {
    /// The bar clock's pass over the resting book: on the bar's walk when [`ExecutionClientPaper::with_path_walk`]
    /// armed it, else on the whole bar (`judge::<false, true>`, the bar pass). Asked only behind `on_bar_eager`'s terms door
    /// (`on_bar_body::<true, true, true>`): a plain book's bar pass calls `judge` itself and tests nothing for the walk.
    #[inline]
    pub(super) fn judge_bar(
        &mut self,
        bar: &Bar,
        sides: Option<&BarSides>,
        arrival: Option<(f64, f64)>,
    ) {
        if self.terms.as_ref().is_some_and(|t| t.path_walk) {
            self.judge_walk(bar, sides, arrival);
        } else {
            self.judge::<false, true>(bar, sides, arrival, None, FillMode::NextOpen);
        }
    }

    /// The resting book judged on each stretch of `bar`'s walk in turn (the module doc), each of `sides` walked
    /// alongside. `arrival` is what the market offered before `bar`, the same for every stretch.
    #[cold]
    #[inline(never)]
    fn judge_walk(&mut self, bar: &Bar, sides: Option<&BarSides>, arrival: Option<(f64, f64)>) {
        let ts = bar.timestamp;
        let own = |stretch: Bar| Bar { symbol: bar.symbol, ..stretch };
        let walk = vike_fills::bar_walk::walk_of(bar, ts).map(own);
        let side_walks = sides.map(|s| {
            (vike_fills::bar_walk::walk_of(&s.bid, ts), vike_fills::bar_walk::walk_of(&s.ask, ts))
        });
        for (k, stretch) in walk.iter().enumerate() {
            let stretch_sides = side_walks
                .as_ref()
                .map(|(bid, ask)| BarSides { bid: bid[k].clone(), ask: ask[k].clone() });
            self.judge::<false, true>(
                stretch,
                stretch_sides.as_ref(),
                arrival,
                None,
                FillMode::NextOpen,
            );
        }
    }
}
