//! HOT: a tick's row found at its number and its price written through the engine's one door (`tick_row`,
//! `write_tick_price`): every quote of a usual tick run. The role's contract and its types:
//! `crates/vike-core/src/runtime/tick_rows.rs`; a row's filing and resolve, the priced pairs and the book hearing:
//! `crates/vike-core/src/runtime/cold/tick_rows.rs`.

use vike_execution::price_board::TickPrice;
use vike_marketdata::Symbol;
use vike_model::Venue;

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// **The row of `(venue, symbol)`**, its plan current, asked first at `at`: a tick's stamped number
    /// (`vike_execution::TickLaneNo::index`) or, on a history stepper's door, the last row hit
    /// ([`CoreHot::tick_row_last`](super::CoreHot::tick_row_last)); else the out-of-line [`Self::tick_row_miss`] (the last row, the map's, a new row), and
    /// its account and audience resolved again when the plan generation moved (cold).
    ///
    /// `inline(always)`: live path, runtime_latency only; every tick asks it, and a stamped tick's answer (any number of
    /// symbols) is two compares and the generation's, all on the one row `get` found (anything else is
    /// [`Self::tick_row_miss`]'s, so the hit reads the rows once, with one bounds test). The number replaces the last
    /// row as the one place asked, so a one-symbol stream pays no second test. F0 2026-12-08 would take it out of line
    /// (with `fold_quote`'s: tick-core -4, tick-core-msg -5 a quote), which waits for a runtime_latency A/B on the latency box.
    ///
    /// How often: once per quote and trade a core folds and per book whose top has both sides: every live quote. A
    /// history tick run's quote that follows a plain one keeps that row instead, unless the run owes work at its time
    /// (`hot/history.rs`).
    #[inline(always)]
    pub(crate) fn tick_row(&mut self, at: usize, venue: Venue, symbol: Symbol) -> usize {
        let hit =
            self.hot.tick_rows.get(at).is_some_and(|r| {
                r.venue == venue && r.symbol == symbol && r.plan == self.hot.plan_gen
            });
        let row = if hit { at } else { self.tick_row_miss(at, venue, symbol) };
        #[cfg(debug_assertions)]
        self.debug_check_tick_row(row);
        row
    }

    /// **The tick's price into its pair's account through the engine's one door** (`Engine::write_tick`, the
    /// `price_board` module doc's "One price, one store"), at the row's kept cell, then onto the venue's other
    /// accounts. The first thing the quote and trade arms do (a book's arm writes its top after its paper books' fold),
    /// so everything after the tick arrives (a paper book's fills on it, a stop it fires, the strategies) reads the one
    /// price it says. A pair no engine takes writes nothing. The
    /// account mark's last price is stamped with the CORE clock (the account's `now_ms`), never the tick's own `ts`: a
    /// venue whose clock runs ahead must not let a print look fresh enough to displace a genuine venue mark.
    ///
    /// The kept cell is written where it sits: the engine is borrowed as a field beside the rows (they are disjoint),
    /// not through [`Self::engine_mut`], which borrows the whole core and made the cell a copy out and back. The mirror
    /// is called only on a `RARE_MULTI_ACCOUNT` core, the guard it opens with: with no two engines of one exchange
    /// no other account can read the price, and the out-of-line call with its arguments cost a single-account tick run
    /// ~35 instr per quote. The in-place write once moved what thin LTO inlined into the simulator's tick loop in the
    /// same bench binary (`tick-sim` +20 instr per quote, 2026-12-02); that loop no longer calls what flipped
    /// (`crates/vike-simulator/src/engine/run_ticks.rs`'s `tick_clock_to`).
    ///
    /// A pair whose price moves a published figure ([`TickRow::priced`]) marks the core's prices moved
    /// (`CoreHot::prices_moved`, published on the cadence); any other marks nothing.
    ///
    /// How often: once per quote and trade a core folds, first thing in its arm, and once per book whose top has both
    /// sides.
    #[inline]
    pub(crate) fn write_tick_price(&mut self, row: usize, price: TickPrice, ts: i64) {
        let r = &mut self.hot.tick_rows[row];
        let Some(engine_index) = r.account else { return };
        self.hot.prices_moved |= r.priced;
        let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
        let engine = if engine_index == 0 {
            &mut self.hot.engine
        } else {
            &mut self.hot.extra_engines[engine_index - 1].1
        };
        let now = engine.now_ms;
        engine.write_tick(key, &mut r.cell, price, ts, now);
        // …and onto the venue's OTHER accounts, on the same core clock, each at its kept cell
        if self.rare & RARE_MULTI_ACCOUNT != 0 {
            let mid = match price {
                TickPrice::Quote { bid, ask } => (bid + ask) / 2.0,
                TickPrice::Trade(px) => px,
            };
            self.mirror_tick_price(row, key, mid, now);
        }
    }
}
