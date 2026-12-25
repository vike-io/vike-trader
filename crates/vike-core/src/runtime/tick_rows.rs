//! HOT: runs on every quote of a usual run (`tick_row`, `write_tick_price`); no split without an F0.
//! **The TICK ROWS**: one row per `(venue, symbol)` a market tick named (a quote, a trade, a book), so the tick lane
//! reads by number what it used to compare as text on every message: which engine takes the pair (the venue's
//! sole-account engine, when it takes the symbol), where that engine's board cell sits (the one store of the tick's
//! price and the account mark's last price, decision 0309 as amended), and which mounts hear the pair. The bar lane's
//! twin is a series' moment plan and its kept cell (`runtime/series.rs`'s `SeriesRoute` and `SeriesMarkSlots`).
//!
//! - **The row is found at the number its tick carries** ([`CoreThread::tick_row`]): a live tick comes stamped with its
//!   pair's number on the core's tick lane (`vike_execution::TickLaneNo`, which its producer asked once of the lane's
//!   registry, `vike_execution::TickLanes`), and a row is filed AT that number, so the tick reads the row there after
//!   comparing its names with the row's: no hash per tick, however its symbols interleave. A history stepper's tick
//!   door, which carries no number, asks the last row hit instead (a one-symbol run asks nothing else). Any other tick
//!   (no number, or a stale one: another lane's) takes the out-of-line path: the last row hit, then a map keyed by the
//!   venue's number and the symbol's handle, hashed by `vike_marketdata::WordHash`; a pair's first tick files its row
//!   (cold, [`CoreThread::file_tick_row`]). Rows are only appended, in the lane registry's order once the core has one
//!   (`CoreCold::tick_lanes`, made with the rows already filed): a number decides how fast a tick finds its row, never
//!   which.
//! - **What only a cold writer moves is a PLAN row** (`runtime/plans.rs`, decision 0308): the account, the audience,
//!   each hearer's bar series and the paper engines a quote is the clock of are resolved at the row's first tick after
//!   [`CoreHot::plan_gen`](super::CoreHot::plan_gen) moved, and a debug build resolves them afresh at every read and asserts they are the kept
//!   ones. The account's inputs are a series route's (an account's start or stop, an engine's symbol set); the audience
//!   is the tick table's row (`CoreThread::tick_audience_of`), and `CoreThread::rebuild_tick_audience`, its one
//!   builder, drops every row's plan ([`CoreThread::drop_tick_row_plans`]): nothing but the tick rows reads that table,
//!   so a rebuild moves no other plan. A hearer's series ([`TickRow::series`]) is the pair's at the hearer's interval,
//!   so a tick step lends its history by number with no map lookup; filing a series drops every row's plan the same
//!   way (`CoreThread::file_series`, once per series).
//! - **The cell is a layout hint**, kept with the stamp it was found at (the board's generation) and dropped with the
//!   account: `PriceBoard::set_quote_slot` writes there with no key compared while the stamp stands, else finds the key
//!   by handle. The same write; only how the cell is found moved.
//! - **A pair whose price moves no published figure leaves the core clean** ([`TickRow::priced`], [`PricedPairs`]): a
//!   price changes only what values a position, and the publish reads it in five places: an engine's position rows
//!   (flat ones too: a closed row's mark source and the sign of its zero move with the price), a coin ledger's coin
//!   (`Engine::coin_rate`), an armed margin lane's live orders (`Engine::live_order_margin`), a mount's ledger rows
//!   (`CoreThread::mount_valuation`) and an armed book's trailing trigger, which the tick lanes ratchet. A pair none of
//!   them names is written as before and marks nothing, so the core publishes nothing for it (the published `marks`,
//!   which no reader asks, are the one list it would have moved); one they name marks the core's prices moved
//!   (`CoreHot::prices_moved`), which the run loop publishes on its cadence, not per idle moment. A conversion rate
//!   never comes from a tick: it rides an admission, a command that marks the core itself (decision 0183, item 5).
//!
//! Nothing here is journaled or published, and a replay core builds its own rows as it folds.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::sync::Arc;

use vike_execution::price_board::TickPrice;
use vike_execution::{Engine, ExecutionClient, TickLanes};
use vike_marketdata::{Symbol, WordHash};
use vike_model::accounts::account_keys::AccountRef;
use vike_model::{InstrumentKey, Venue};

use super::CoreThread;
use super::RARE_MULTI_ACCOUNT;

/// One `(venue, symbol)`'s tick row (the module doc).
#[derive(Debug)]
pub(crate) struct TickRow {
    pub(crate) venue: Venue,
    pub(crate) symbol: Symbol,
    /// The plan generation `account` and `audience` were resolved at (`0`: never).
    pub(crate) plan: u64,
    /// The venue's sole-account engine when it takes the symbol: the engine whose board a tick writes and whose account
    /// mark it moves (the `Ingest::Quote` arm's `engine_index_for_route_key` and `Engine::accepts_symbol_key`).
    /// The default account only, never `CoreThread::account_of`'s fallback: decision 0208 verdict 1.
    pub(crate) account: Option<usize>,
    /// The account's board cell, with the board generation it was found at (`PriceBoard::set_quote_slot`).
    pub(crate) cell: Option<(u64, usize)>,
    /// The mount slots that hear the pair's ticks, in mount order: the tick table's row as it was at `plan`.
    pub(crate) audience: Box<[usize]>,
    /// Beside [`Self::audience`], one entry a hearer: the id of the pair's bar series at that hearer's interval
    /// (`CoreThread::series_of`, `u32::MAX` for none), what its tick step lends as the history `on_bar` would see. As
    /// of `plan` and of the series filed then: filing a series drops every row's plan (`CoreThread::file_series`).
    pub(crate) series: Box<[u32]>,
    /// The engines whose paper book a quote of the pair is the clock of (`CoreThread::quote_paper_books`), in engine
    /// order: every running engine of the venue STATED paper that takes the symbol, as they were at `plan`.
    pub(crate) paper: Box<[usize]>,
    /// Whether the pair's price moves a published figure ([`PricedPairs`]): a tick marks the core's prices moved only
    /// then. `true` while the pairs are not derived (a fresh core, a fault), never stale towards `false` while the core
    /// is clean (each input that can set it moves [`PricedPairs`]' stamp and marks the core dirty, and the publish
    /// derives the pairs again first).
    pub(crate) priced: bool,
}

/// [`CoreCold::tick_row_index`]: a row's number by the venue's number and the symbol's handle.
pub(crate) type TickRowIndex = HashMap<(usize, Symbol), usize, BuildHasherDefault<WordHash>>;

/// **The pairs whose price moves a published figure** (the module doc's last item), derived at a publish when what it
/// read moved since ([`CoreThread::refresh_priced`]), and what it read. Every input it reads is written only by
/// something that marks the core dirty (a fill, an order event with the margin lane armed, a restore, a mount or an
/// arm), so while the core is clean the pairs are current: a tick of a pair outside them has nothing to publish.
#[derive(Debug, Default)]
pub(crate) struct PricedPairs {
    /// Whether `keys` and every row's bit were derived from the inputs below; `false` prices every pair.
    valid: bool,
    keys: HashSet<InstrumentKey, BuildHasherDefault<WordHash>>,
    /// Per engine, primary first, what the derivation read of it.
    engines: Vec<PricedEngine>,
    /// The armed books, each its key and whether it held an arm.
    arms: Vec<(InstrumentKey, bool)>,
    /// `CoreCold::mount_epoch` at the derivation (a mount or an unmount moves the ledgers' list).
    mount_epoch: u64,
}

/// What [`PricedPairs`] read of one engine: its position rows (only ever appended, but by a restore, which counts a
/// valuation write), its valuation writes (every fill, funding, balance, restore and coin book:
/// `Account::valuation_writes`), and its registry's writes while its margin lane is armed (a live order's price is
/// in its published free buying power only then).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PricedEngine {
    positions: usize,
    writes: u64,
    orders: Option<(u64, u64)>,
}

impl PricedEngine {
    fn of<C: ExecutionClient>(e: &Engine<C>) -> Self {
        PricedEngine {
            positions: e.account.positions.len(),
            writes: e.account.valuation_writes(),
            orders: crate::snapshot::margin_on(e).then(|| e.registry.writes()),
        }
    }
}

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

    /// [`Self::tick_row`] when the row at `at` is another pair's or its plan is stale: the row (the one at `at`, the last
    /// one, the map's or a new one, [`Self::find_tick_row`]), its plan resolved again when the generation moved. Cold: a
    /// stamped tick comes here on its pair's first tick and after a writer, and so does a one-pair run; a tick with no
    /// number or a stale one comes here every time.
    #[cold]
    #[inline(never)]
    fn tick_row_miss(&mut self, at: usize, venue: Venue, symbol: Symbol) -> usize {
        let names = |r: &TickRow| r.venue == venue && r.symbol == symbol;
        let last = self.hot.tick_row_last;
        let row = if self.hot.tick_rows.get(at).is_some_and(names) {
            at
        } else if self.hot.tick_rows.get(last).is_some_and(names) {
            last
        } else {
            self.find_tick_row(venue, symbol)
        };
        if self.hot.tick_rows[row].plan != self.hot.plan_gen {
            self.resolve_tick_row(row);
        }
        row
    }

    /// [`Self::tick_row`] past the row asked and the last row: the map's, else a new one ([`Self::file_tick_row`]). Cold:
    /// a run that names one pair, or stamps its ticks, never comes here after a pair's first tick.
    #[cold]
    #[inline(never)]
    fn find_tick_row(&mut self, venue: Venue, symbol: Symbol) -> usize {
        let row = match self.cold.tick_row_index.get(&(venue as usize, symbol)) {
            Some(&row) => row,
            None => self.file_tick_row(venue, symbol),
        };
        self.hot.tick_row_last = row;
        row
    }

    /// **A new pair's row**, filed at the pair's number on the core's tick lane when it has one (`CoreCold::tick_lanes`):
    /// first a row for every pair the lane numbered before it and the core has not filed (a producer asked their numbers
    /// and their ticks have not come yet), in the lane's order, so each row stands at its pair's number. With no lane,
    /// or should the lane's order and the rows part (a number past `u32`), the row is appended.
    #[cold]
    #[inline(never)]
    fn file_tick_row(&mut self, venue: Venue, symbol: Symbol) -> usize {
        if let Some(lanes) = self.cold.tick_lanes.clone() {
            let no = lanes.number(InstrumentKey { venue, symbol }).index();
            while self.hot.tick_rows.len() <= no {
                let Some(k) = lanes.key(self.hot.tick_rows.len()) else { break };
                self.push_tick_row(k.venue, k.symbol);
            }
            if self.hot.tick_rows.get(no).is_some_and(|r| r.venue == venue && r.symbol == symbol) {
                return no;
            }
        }
        self.push_tick_row(venue, symbol)
    }

    /// One row appended for `(venue, symbol)`, its plan never resolved, priced as the pairs stand, and kept in the map
    /// unless the pair has one.
    fn push_tick_row(&mut self, venue: Venue, symbol: Symbol) -> usize {
        let priced = self.prices_a_figure(InstrumentKey { venue, symbol });
        self.hot.tick_rows.push(TickRow {
            venue,
            symbol,
            plan: 0,
            account: None,
            cell: None,
            audience: Box::default(),
            series: Box::default(),
            paper: Box::default(),
            priced,
        });
        let row = self.hot.tick_rows.len() - 1;
        self.cold.tick_row_index.entry((venue as usize, symbol)).or_insert(row);
        row
    }

    /// **This core's tick lane** (`CoreCold::tick_lanes`), made on first ask with every row already filed numbered in
    /// row order, so each row stands at its pair's number from then on: what the core's handle hands its `TickSender`s
    /// (`spawn_core_multi`) and the history stepper stamps from (`crate::history::CoreStepper::pair_no`).
    pub(crate) fn tick_lanes(&mut self) -> Arc<TickLanes> {
        let rows = &self.hot.tick_rows;
        let lanes = self.cold.tick_lanes.get_or_insert_with(|| {
            let lanes = TickLanes::default();
            for r in rows {
                lanes.number(InstrumentKey { venue: r.venue, symbol: r.symbol });
            }
            Arc::new(lanes)
        });
        Arc::clone(lanes)
    }

    /// Row `row`'s account and audience, resolved as they stand, at the current generation; an account that moved drops the
    /// kept slots (they are another engine's). Cold: a row's first tick after a writer.
    #[cold]
    #[inline(never)]
    fn resolve_tick_row(&mut self, row: usize) {
        let (account, audience, paper) = self.tick_row_now(row);
        let series = self.hearer_series(row, &audience);
        if let Some(lanes) = &self.cold.tick_lanes {
            let r = &self.hot.tick_rows[row];
            let key = InstrumentKey { venue: r.venue, symbol: r.symbol };
            lanes.set_book_unheard(key, !self.books_heard(&audience, &paper));
        }
        let plan = self.hot.plan_gen;
        let r = &mut self.hot.tick_rows[row];
        if r.account != account {
            r.cell = None;
        }
        r.account = account;
        r.audience = audience;
        r.series = series;
        r.paper = paper;
        r.plan = plan;
    }

    /// **The tick's price into its pair's account through the engine's one door** (`Engine::write_tick`, the
    /// `price_board` module doc's "One price, one store"), at the row's kept cell, then onto the venue's other
    /// accounts. The first thing every tick arm does, so everything after the tick arrives (a paper book's fills on
    /// it, a stop it fires, the strategies) reads the one price it says. A pair no engine takes writes nothing. The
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

    /// Whether a price of `key` moves a published figure, as [`PricedPairs`] last derived them: every pair while they
    /// are not derived. Out of line: the market lane's drain asks it per mark, and it names a cold field.
    #[inline(never)]
    pub(crate) fn prices_a_figure(&self, key: InstrumentKey) -> bool {
        let p = &self.cold.priced;
        !p.valid || p.keys.contains(&key)
    }

    /// **The publish's first step**: [`PricedPairs`] derived again when anything it read moved since, else kept. A
    /// handful of loads per engine and per armed book when nothing moved.
    pub(crate) fn refresh_priced(&mut self) {
        if !self.priced_inputs_stand() {
            self.derive_priced();
        }
    }

    /// Whether every input [`PricedPairs`] read stands as it read it.
    fn priced_inputs_stand(&self) -> bool {
        let p = &self.cold.priced;
        let arms = &self.cold.emulated.order_emulation_arms;
        p.valid
            && p.mount_epoch == self.cold.mount_epoch
            && p.engines.len() == 1 + self.hot.extra_engines.len()
            && std::iter::once(&self.hot.engine)
                .chain(self.hot.extra_engines.iter().map(|(_, e)| e))
                .zip(&p.engines)
                .all(|(e, read)| PricedEngine::of(e) == *read)
            && p.arms.len() == arms.len()
            && arms
                .iter()
                .zip(&p.arms)
                .all(|((key, book), &(k, held))| *key == k && !book.is_empty() == held)
    }

    /// [`PricedPairs`] from the facts as they stand (the module doc's five readers), and every row's bit from them.
    /// Cold: a publish after a fill, an order event with the margin lane armed, a restore, a mount or an arm.
    #[cold]
    #[inline(never)]
    fn derive_priced(&mut self) {
        let mut keys = std::mem::take(&mut self.cold.priced.keys);
        let mut engines = std::mem::take(&mut self.cold.priced.engines);
        keys.clear();
        engines.clear();
        for e in
            std::iter::once(&self.hot.engine).chain(self.hot.extra_engines.iter().map(|(_, e)| e))
        {
            keys.extend(e.account.positions.keys().map(|(key, _side)| *key));
            keys.extend(e.account.coin_key());
            if crate::snapshot::margin_on(e) {
                for mo in e.registry.live() {
                    let venue = mo.request.venue;
                    if mo.request.combo_legs.is_empty() {
                        keys.insert(InstrumentKey { venue, symbol: mo.request.symbol });
                    }
                    keys.extend(
                        mo.request
                            .combo_legs
                            .iter()
                            .map(|l| InstrumentKey { venue, symbol: l.symbol }),
                    );
                }
            }
            engines.push(PricedEngine::of(e));
        }
        // A mount's ledger rows a price values: its own instrument's and each leg's that holds a position.
        for (i, ledger) in self.hot.mount_attribution.iter().enumerate() {
            if ledger.size != 0.0
                && let Some(own) = self.cold.mount_vs.get(i)
            {
                keys.insert(*own);
            }
            keys.extend(ledger.legs.iter().filter(|l| l.attr.size != 0.0).map(|l| l.key));
        }
        let arms: Vec<(InstrumentKey, bool)> = self
            .cold
            .emulated
            .order_emulation_arms
            .iter()
            .map(|(key, book)| (*key, !book.is_empty()))
            .collect();
        keys.extend(arms.iter().filter(|(_, held)| *held).map(|(key, _)| *key));
        for r in &mut self.hot.tick_rows {
            r.priced = keys.contains(&InstrumentKey { venue: r.venue, symbol: r.symbol });
        }
        self.cold.priced =
            PricedPairs { valid: true, keys, engines, arms, mount_epoch: self.cold.mount_epoch };
    }

    /// Every pair priced until the next publish derives them: what a publish that panicked leaves.
    pub(crate) fn price_every_pair(&mut self) {
        self.cold.priced.valid = false;
        for r in &mut self.hot.tick_rows {
            r.priced = true;
        }
    }

    /// Every tick row resolved again at its next tick: what [`Self::rebuild_tick_audience`], the tick table's one
    /// builder, ends in (cold). The rows copy that table's rows and nothing else reads it, so the plan generation stays.
    pub(crate) fn drop_tick_row_plans(&mut self) {
        for r in &mut self.hot.tick_rows {
            r.plan = 0;
        }
        self.hear_every_book();
    }

    /// **Whether a reader on this core takes a pair's L2 books**, its row's `audience` and `paper` as planned: a mount
    /// that hears the pair's ticks, or a paper book that folds books (`CoreCold::paper_book_engines`). The lane's word
    /// (`vike_execution::TickLanes::set_book_unheard`) lets the CEX feed's book fold keep a book no one reads instead of
    /// copying it for the core every update; the pair's quotes and trades still come, so its price, its marks, its
    /// stops and its paper fills move as before.
    /// shortcut: every hearer of the pair's ticks counts as a book reader, since no strategy states yet whether its
    /// `on_l2_book` does anything; when strategies declare it, filter `audience` by that declaration here.
    fn books_heard(&self, audience: &[usize], paper: &[usize]) -> bool {
        !audience.is_empty() || paper.iter().any(|e| self.cold.paper_book_engines.contains(e))
    }

    /// Every pair's books heard again until its row is planned anew ([`Self::books_heard`]): where a writer drops the
    /// tick rows' plans, so a book a new hearer reads is never kept back under the old plan's word.
    pub(crate) fn hear_every_book(&self) {
        if let Some(lanes) = &self.cold.tick_lanes {
            lanes.hear_every_book();
        }
    }

    /// Row `row`'s account, audience and paper engines from the facts as they stand: what the tick lane asked by text per
    /// message.
    fn tick_row_now(&self, row: usize) -> (Option<usize>, Box<[usize]>, Box<[usize]>) {
        let r = &self.hot.tick_rows[row];
        let symbol = r.symbol;
        let account = self
            .engine_index_for_route_key(AccountRef::sole_account_of(r.venue))
            .filter(|&e| self.engine(e).accepts_symbol_key(symbol));
        let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
        let audience = self.tick_audience_of(key).map(|a| a.to_vec().into_boxed_slice());
        // `quote_paper_books`' filter, in engine order (an engine's tier is told before it joins: no writer moves it)
        let paper = (0..=self.hot.extra_engines.len())
            .filter(|&i| {
                let engine = self.engine(i);
                engine.venue == r.venue
                    && engine.stated_tier() == Some(vike_model::AccountTier::Paper)
                    && engine.accepts_symbol_key(symbol)
                    && !self.is_retired(i)
            })
            .collect();
        (account, audience.unwrap_or_default(), paper)
    }

    /// Row `row`'s [`TickRow::series`] for the hearers `audience`, from the series filed now: each hearer's series of
    /// the row's pair at its own interval (`CoreThread::mount_interval`), by the map's lookup once per hearer here
    /// rather than per tick.
    fn hearer_series(&self, row: usize, audience: &[usize]) -> Box<[u32]> {
        let r = &self.hot.tick_rows[row];
        let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
        // an id past `u32` would read as none: no core holds 4 billion series (an entry is ~300 bytes)
        let id = |slot: usize| {
            self.series_of(key, self.mount_interval(slot))
                .map_or(u32::MAX, |id| u32::try_from(id).unwrap_or(u32::MAX))
        };
        audience.iter().map(|&slot| id(slot)).collect()
    }

    /// A debug build's check of every read: the kept account, audience and hearers' series are what the facts give now
    /// (a writer that moved one without moving the plan generation fails here, as `runtime/plans.rs` asks).
    #[cfg(debug_assertions)]
    pub(crate) fn debug_check_tick_row(&self, row: usize) {
        let r = &self.hot.tick_rows[row];
        let (account, audience, paper) = self.tick_row_now(row);
        let series = self.hearer_series(row, &audience);
        debug_assert_eq!(
            (r.account, &*r.audience, &*r.series, &*r.paper),
            (account, &*audience, &*series, &*paper),
            "the tick row of {:?} {} moved with no writer moving the plan generation",
            r.venue,
            r.symbol
        );
    }
}
