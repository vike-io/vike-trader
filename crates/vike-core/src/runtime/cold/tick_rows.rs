//! COLD: the tick rows' rare code: a row's miss, its filing and its plan's resolve (`tick_row_miss`, `find_tick_row`,
//! `file_tick_row`, `push_tick_row`, `resolve_tick_row`, `tick_row_now`, `hearer_series`) and the rows' index
//! (`TickRowIndex`), the core's tick lane (`tick_lanes`), the pairs whose price moves a published figure
//! (`PricedPairs`, `PricedEngine`, `refresh_priced`, `derive_priced`, `prices_a_figure`, `price_every_pair`), the
//! drop of the rows' plans and the lane's book hearing (`drop_tick_row_plans`, `books_heard`, `hear_every_book`),
//! and a debug build's check of every read. The role's contract and its row (`TickRow`):
//! `crates/vike-core/src/runtime/tick_rows.rs`; the read and the write every tick pays:
//! `crates/vike-core/src/runtime/hot/tick_rows.rs`.

use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;

use crate::runtime::tick_rows::TickRow;
use vike_execution::TickLanes;
use vike_marketdata::{Symbol, WordHash};
use vike_model::{InstrumentKey, Venue};

use super::*;

/// [`CoreCold::tick_row_index`]: a row's number by the venue's number and the symbol's handle.
pub(crate) type TickRowIndex = HashMap<(usize, Symbol), usize, BuildHasherDefault<WordHash>>;

/// **The pairs whose price moves a published figure** (the role's contract, its last item), derived at a publish when
/// what it read moved since ([`CoreThread::refresh_priced`]), and what it read. Every input it reads is written only
/// by something that marks the core dirty (a fill, an order event with the margin lane armed, a restore, a mount or
/// an arm), so while the core is clean the pairs are current: a tick of a pair outside them has nothing to publish.
#[derive(Debug, Default)]
pub(crate) struct PricedPairs {
    /// Whether `keys` and every row's bit were derived from the inputs below; `false` prices every pair.
    pub(super) valid: bool,
    pub(super) keys: HashSet<InstrumentKey, BuildHasherDefault<WordHash>>,
    /// Per engine, primary first, what the derivation read of it.
    pub(super) engines: Vec<PricedEngine>,
    /// The armed books, each its key and whether it held an arm.
    pub(super) arms: Vec<(InstrumentKey, bool)>,
    /// `CoreCold::mount_epoch` at the derivation (a mount or an unmount moves the ledgers' list).
    pub(super) mount_epoch: u64,
}

/// What [`PricedPairs`] read of one engine: its position rows (only ever appended, but by a restore, which counts a
/// valuation write), its valuation writes (every fill, funding, balance, restore and coin book:
/// `Account::valuation_writes`), and its registry's writes while its margin lane is armed (a live order's price is
/// in its published free buying power only then).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PricedEngine {
    positions: usize,
    writes: u64,
    orders: Option<(u64, u64)>,
}

impl PricedEngine {
    /// How often: once per engine per publish (`priced_inputs_stand`), and once per engine at each derivation
    /// (`derive_priced`).
    pub(super) fn of<C: ExecutionClient>(e: &Engine<C>) -> Self {
        PricedEngine {
            positions: e.account.positions.len(),
            writes: e.account.valuation_writes(),
            orders: crate::snapshot::margin_on(e).then(|| e.registry.writes()),
        }
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// [`Self::tick_row`] when the row at `at` is another pair's or its plan is stale: the row (the one at `at`, the last
    /// one, the map's or a new one, [`Self::find_tick_row`]), its plan resolved again when the generation moved. Cold: a
    /// stamped tick comes here on its pair's first tick and after a writer, and so does a one-pair run; a tick with no
    /// number or a stale one comes here every time.
    ///
    /// How often: once per pair at its first tick and at its first after the plan generation moved; every tick that
    /// carries no number or a stale one and whose row is not the one asked.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn tick_row_miss(
        &mut self,
        at: usize,
        venue: Venue,
        symbol: Symbol,
    ) -> usize {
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
    ///
    /// How often: once per tick whose row is neither the one asked nor the last hit: a pair's first tick, and an
    /// unstamped tick of a run that interleaves pairs.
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
    ///
    /// How often: once per pair, at its first tick.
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
    ///
    /// How often: once per row filed: a pair's first tick, and each pair the lane numbered before it.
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
    ///
    /// How often: once per handle spawned (`spawn_core_multi`) and once per pair a history caller numbers
    /// (`CoreStepper::pair_no`); the lane itself is made once.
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
    /// kept slots (they are another engine's).
    ///
    /// How often: once per row at its first tick after the plan generation moved or its plan was dropped.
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

    /// Whether a price of `key` moves a published figure, as [`PricedPairs`] last derived them: every pair while they
    /// are not derived. Out of line: the market lane's drain asks it per mark, and it names a cold field.
    ///
    /// How often: once per mark and per top the market lane's drain folds (`drain_market`), and once per tick row
    /// filed.
    #[inline(never)]
    pub(crate) fn prices_a_figure(&self, key: InstrumentKey) -> bool {
        let p = &self.cold.priced;
        !p.valid || p.keys.contains(&key)
    }

    /// **The publish's first step**: [`PricedPairs`] derived again when anything it read moved since, else kept. A
    /// handful of loads per engine and per armed book when nothing moved.
    ///
    /// How often: once per publish.
    pub(crate) fn refresh_priced(&mut self) {
        if !self.priced_inputs_stand() {
            self.derive_priced();
        }
    }

    /// Whether every input [`PricedPairs`] read stands as it read it.
    ///
    /// How often: once per publish.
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

    /// [`PricedPairs`] from the facts as they stand (`runtime/tick_rows.rs`'s module doc's five readers), and every
    /// row's bit from them.
    ///
    /// How often: once per publish after a fill, an order event with the margin lane armed, a restore, a mount or an
    /// arm.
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
    ///
    /// How often: once per publish that panicked.
    pub(crate) fn price_every_pair(&mut self) {
        self.cold.priced.valid = false;
        for r in &mut self.hot.tick_rows {
            r.priced = true;
        }
    }

    /// Every tick row resolved again at its next tick: what [`Self::rebuild_tick_audience`], the tick table's one
    /// builder, ends in (cold). The rows copy that table's rows and nothing else reads it, so the plan generation stays.
    ///
    /// How often: once per rebuild of the tick table, and once per series filed.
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
    /// shortcut: every hearer of the pair's ticks counts as a book reader, though a strategy states whether it hears
    /// books (`vike_model::StrategyHears::BOOKS`); filter `audience` by that bit here when unread books cost a run.
    ///
    /// How often: once per tick row resolved, on a core with a tick lane.
    fn books_heard(&self, audience: &[usize], paper: &[usize]) -> bool {
        !audience.is_empty() || paper.iter().any(|e| self.cold.paper_book_engines.contains(e))
    }

    /// Every pair's books heard again until its row is planned anew ([`Self::books_heard`]): where a writer drops the
    /// tick rows' plans, so a book a new hearer reads is never kept back under the old plan's word.
    ///
    /// How often: once per writer of a planned fact ([`Self::move_plans`]) and per drop of the tick rows' plans.
    pub(crate) fn hear_every_book(&self) {
        if let Some(lanes) = &self.cold.tick_lanes {
            lanes.hear_every_book();
        }
    }

    /// Row `row`'s account, audience and paper engines from the facts as they stand.
    ///
    /// How often: once per tick row resolved; a debug build asks it at every read of a row.
    fn tick_row_now(&self, row: usize) -> (Option<usize>, Box<[usize]>, Box<[usize]>) {
        let r = &self.hot.tick_rows[row];
        let symbol = r.symbol;
        let account = self
            .engine_index_for_route_key(AccountRef::sole_account_of(r.venue))
            .filter(|&e| self.engine(e).accepts_symbol_key(symbol));
        let key = vike_model::InstrumentKey { venue: r.venue, symbol: r.symbol };
        let audience = self.tick_audience_of(key).map(|a| a.to_vec().into_boxed_slice());
        // the paper books `quote_paper_books` hands the quote, in engine order (an engine's tier is told before it
        // joins: no writer moves it)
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
    ///
    /// How often: once per tick row resolved; a debug build asks it at every read of a row.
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
    ///
    /// How often: a debug build only: once per read of a tick row.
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
