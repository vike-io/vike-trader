//! Resolver-priced valuation: equity, the sizing ceiling, own PnL, margin in use, exposure.

use super::{Engine, ExecutionClient};
use crate::price_board::{PriceBoard, PriceBoardCell, TickPrice};
use vike_model::InstrumentKey;

mod increment;
mod margin;

/// One account position's valuation inputs, in the engine's dense table (`Engine::valuation_slots`, at the
/// position's index): the interned key it was filled for, the index of its price-board cell (`None`: the board held
/// none) and its contract value, each what a lookup by handle answered when the slot was filled.
#[derive(Debug, Clone, Copy)]
pub(super) struct ValuationSlot {
    key: InstrumentKey,
    cell: Option<usize>,
    value: vike_model::ContractValue,
}

/// **The base a fill's equity is incremented from inside a fill scope** (`Engine::equity_cold`; the rule is the
/// module doc of `crates/vike-execution/src/execution_engine/valuation/increment.rs`): each position's unrealized PnL
/// and their running compensated sum after the scope's last fill, and the account's write count they stand at; and a
/// plain moment's strategy equity, kept from its first ask (`Engine::moment_equity`).
#[derive(Debug, Default)]
pub(super) struct EquityIncrement {
    /// A fill scope is open (`Engine::open_fill_scope`): the core holds every price of this engine's board where it
    /// stands until `Engine::close_fill_scope`. Read by a SCOPED fill only.
    scope: bool,
    /// `sum` and `terms` stand: valued in the open scope, and since then only the fills that incremented them moved the
    /// account and no fill wrote a mark.
    valid: bool,
    /// `Account::valuation_writes` right after the fill that left them.
    writes: u64,
    /// The unrealized PnL's running sum after that fill: its `total()` is the walk's answer for the book it valued.
    sum: vike_math::summation::CompensatedSum,
    /// Each position's unrealized PnL then, at its index in `Account::positions` (positions are only appended).
    terms: Vec<f64>,
    /// A plain moment's strategy equity, `None` until a strategy of the moment asks (`Engine::moment_equity`); the core
    /// forgets it as each plain moment's steps begin (`Engine::forget_moment_equity`).
    moment: std::cell::Cell<Option<f64>>,
    /// The strategy equity a moment's bar steps and close fills SHARE (`Engine::shared_equity_kept`), with the key it
    /// was kept under (the core's number of the moment, `Account::valuation_writes`, `now_ms`); `None` until the first
    /// keep. A figure of an earlier moment never answers, so opening a moment writes no engine.
    shared: std::cell::Cell<Option<(u64, u64, i64, f64)>>,
}

/// The debug check's bound on an incremented unrealized term (`Engine::debug_check_increment`), in units of
/// `f64::EPSILON` times the terms' scale Σ|term|: two compensated sums of the same terms differ by about two such
/// units at most, so four leave room and a stale base, off by a whole term's move, still fails.
#[cfg(debug_assertions)]
const INCREMENT_ULPS: f64 = 4.0;

impl<C: ExecutionClient> Engine<C> {
    /// **A bar's closing price, written into this engine through its ONE door** (decision 0309 as amended 2026-12-02,
    /// the `price_board` module doc's "One price, one store"): the board's bar-close rung stamped `ts` (the bar's own
    /// time) and the cell's last price stamped `now_ms` (the core clock), which the account mark reads under
    /// `MarkSource::BarClose`'s law ([`Self::account_mark`]), then the valuation table caught up when the write found
    /// or made its cell (a close at the kept index moves no position, cell or contract value, and every other writer
    /// of those syncs its own: [`Self::sync_valuation_slots`]' list). `slots` holds where the key's last close was
    /// written, kept by the caller (the closed-bar lane keeps it on its series; a caller with none passes a default)
    /// and updated in place for the next one. `inline`: the closed-bar lane calls it per bar, from another crate. A
    /// bar's write is field writes; the account's first mark and the table's catch-up are [`Self::bar_close_rare`]'s,
    /// out of line, so the common write keeps no frame of its own (callgrind, 2026-12-08: 46 instr a bar, 13 of them
    /// its frame).
    #[inline]
    pub fn write_bar_close(
        &mut self,
        key: InstrumentKey,
        slots: &mut crate::price_board::BarCloseSlots,
        px: f64,
        ts: i64,
        now_ms: i64,
    ) {
        let (first, found) =
            self.price_board.set_bar_close_slot(&mut slots.cell, key, px, ts, now_ms);
        if first || found {
            self.bar_close_rare(key, px, now_ms, first, found);
        }
    }

    /// [`Self::write_bar_close`]'s rare work: the account's first mark of `key` when the cell held no last price before
    /// (`first`), and the valuation table caught up when the write found or made its cell (`found`). Cold: a key's
    /// first close and the first after the board's layout moved.
    #[cold]
    #[inline(never)]
    fn bar_close_rare(
        &mut self,
        key: InstrumentKey,
        px: f64,
        now_ms: i64,
        first: bool,
        found: bool,
    ) {
        if first {
            self.account.note_mark_key(key, px, crate::MarkSource::BarClose, now_ms);
        }
        if found {
            self.sync_valuation_slots();
        }
    }

    /// **A tick's price, written into this engine through its ONE door**, the tick lane's twin of
    /// [`Self::write_bar_close`]: the board's rung stamped `ts` (the tick's own time: the quote's two sides for
    /// [`TickPrice::Quote`], the last trade for [`TickPrice::Trade`]) and the cell's last price at the tick's mid (a
    /// print's price) stamped `now_ms` (the core clock), which the account mark reads under `MarkSource::TradeTick`'s
    /// law (a fresh venue mark keeps it). `cell` holds where the key's last tick was written, kept by the caller (the
    /// tick row) and updated in place. Unlike the bar door it does NOT catch the valuation table up: a quote opens a
    /// board cell once per pair, and the fill fold syncs it, while a sync per tick measured +25 instr/quote on the tick
    /// bench, and a sync only when the kept index did not stand +3 for its test plus +9 for the idle walk then reading a
    /// fresh table (2026-12-04; a stale table only sends the walk to the law, the same answer). `inline`: the tick lane
    /// calls it per quote, trade and book, from another crate.
    #[inline]
    pub fn write_tick(
        &mut self,
        key: InstrumentKey,
        cell: &mut Option<(u64, usize)>,
        price: TickPrice,
        ts: i64,
        now_ms: i64,
    ) {
        let first = match price {
            TickPrice::Quote { bid, ask } => {
                self.price_board.set_quote_slot(cell, key, bid, ask, ts, now_ms)
            }
            TickPrice::Trade(px) => self.price_board.set_last_trade_slot(cell, key, px, ts, now_ms),
        };
        if first {
            let mid = match price {
                TickPrice::Quote { bid, ask } => (bid + ask) / 2.0,
                TickPrice::Trade(px) => px,
            };
            self.account.note_mark_key(key, mid, crate::MarkSource::TradeTick, now_ms);
        }
    }

    /// **A price that reaches the account mark and no rung of this engine's board** (`MarkSource::BarClose` or
    /// `TradeTick`): the cell's last price alone, stamped `now_ms` (the core clock). The mirror of a tick onto a venue's
    /// other accounts, a labelled engine's fanned-out quote mid, an admission's seed. Cold: no kept index.
    pub fn write_last_price(
        &mut self,
        key: InstrumentKey,
        px: f64,
        source: crate::MarkSource,
        now_ms: i64,
    ) {
        let (first, made) = self.price_board.set_last(key, px, source, now_ms);
        if first {
            self.account.note_mark_key(key, px, source, now_ms);
        }
        if made {
            self.sync_valuation_slots();
        }
    }

    /// [`Self::write_last_price`] at `cell`, where the key's last price was written, kept by the caller and updated in
    /// place (`PriceBoard::set_last_slot`): the same write, the account's first mark and the valuation table's catch-up
    /// on the same answers. The mirror of a tick onto a venue's other accounts (`vike_core`'s
    /// `CoreThread::mirror_tick_price`), once per quote, trade and book per account: a field write while the kept cell
    /// stands and holds a last price (`PriceBoard::renew_last_slot`, which marks no first price and makes no cell, so
    /// nothing follows it), everything else [`Self::write_last_price_slot_rare`]'s. `inline`: per tick per account.
    #[inline]
    pub fn write_last_price_slot(
        &mut self,
        key: InstrumentKey,
        cell: &mut Option<(u64, usize)>,
        px: f64,
        source: crate::MarkSource,
        now_ms: i64,
    ) {
        if !self.price_board.renew_last_slot(*cell, px, source, now_ms) {
            self.write_last_price_slot_rare(key, cell, px, source, now_ms);
        }
    }

    /// [`Self::write_last_price_slot`] past its common case: the board's slot write (`PriceBoard::set_last_slot`), the
    /// account's first mark and the valuation table's catch-up. Cold: a key's first mirrored price and the first after
    /// the board's layout moved.
    #[cold]
    #[inline(never)]
    fn write_last_price_slot_rare(
        &mut self,
        key: InstrumentKey,
        cell: &mut Option<(u64, usize)>,
        px: f64,
        source: crate::MarkSource,
        now_ms: i64,
    ) {
        let (first, made) = self.price_board.set_last_slot(cell, key, px, source, now_ms);
        if first {
            self.account.note_mark_key(key, px, source, now_ms);
        }
        if made {
            self.sync_valuation_slots();
        }
    }

    /// **A venue's own mark into the account mark slot** (`MarkSource::VenueMark` or `ReconcileMark`), the slot's one
    /// engine door: `Account::set_mark_from_key` (the guard; a venue mark always lands), and when it landed the cell's
    /// last price is cleared, written before it (the `price_board` module doc's "One price, one store"). The caller
    /// writes the board's rung itself, if any (a mark stream and a fill its mark rung, the price tap a quote). Returns
    /// whether the mark landed.
    pub fn write_venue_mark(
        &mut self,
        key: InstrumentKey,
        px: f64,
        source: crate::MarkSource,
        now_ms: i64,
    ) -> bool {
        debug_assert!(source.is_venue_mark(), "{source:?} is no venue mark");
        let landed = self.account.set_mark_from_key(key, px, source, now_ms);
        if landed {
            self.price_board.clear_last(key);
        }
        landed
    }

    /// **The account mark of `key`**: the one untagged price a hook without a price of its own, the published
    /// `CoreSnapshot::marks`, a journal `Snapshot` and the fallbacks read. A view over the one price store: the account
    /// slot's venue mark (or a restored price) and the board cell's last price, under `MarkSource`'s law in closed form
    /// (`Account::mark_over`). `None` while neither holds one. Cold: one cell lookup and one slot lookup.
    pub fn account_mark(&self, key: InstrumentKey) -> Option<f64> {
        match self.price_board.cell(key).and_then(|c| c.last) {
            Some(last) => Some(self.account.mark_over(key, last).0),
            None => self.account.mark_of(key),
        }
    }

    /// [`Self::account_mark`] read through `kept`, where the last read of a key found its two entries (a mount's broker
    /// keeps one for its orders' events and fills): by index while `kept` is `key`'s, the board's layout stands (its
    /// generation is this board's and this layout's alone, so the cell there is still `key`'s) and the account slot's
    /// entry there is still `key`'s, else looked up by key and kept. The same law over the same two entries, so the
    /// same answer: a debug build asserts the bits.
    #[inline]
    pub fn account_mark_kept(
        &self,
        key: InstrumentKey,
        kept: &std::cell::Cell<Option<crate::price_board::AccountMarkSlots>>,
    ) -> Option<f64> {
        if let Some(at) = kept.get()
            && at.key == key
            && at.cell.0 == self.price_board.slot_key().1
            && let Some(last) = self.price_board.cell_at(at.cell.1).and_then(|c| c.last)
            && let Some((px, _, _)) = self.account.mark_over_at(key, last, at.meta)
        {
            debug_assert_eq!(
                Some(px.to_bits()),
                self.account_mark(key).map(f64::to_bits),
                "{key:?}'s account mark read by its kept index moved off the lookup's"
            );
            return Some(px);
        }
        self.account_mark_keep(key, kept)
    }

    /// [`Self::account_mark_kept`] once `kept` does not stand: the lookup by key, and its two indices kept when the
    /// account slot holds the key. Cold: a mount's first read of its key, and the first after the layout moved.
    #[cold]
    #[inline(never)]
    fn account_mark_keep(
        &self,
        key: InstrumentKey,
        kept: &std::cell::Cell<Option<crate::price_board::AccountMarkSlots>>,
    ) -> Option<f64> {
        let found = self.price_board.cell_index(key);
        let Some((cell, last)) =
            found.and_then(|cell| Some((cell, self.price_board.cell_at(cell)?.last?)))
        else {
            return self.account.mark_of(key);
        };
        if let Some(meta) = self.account.mark_meta_index(key) {
            let generation = self.price_board.slot_key().1;
            kept.set(Some(crate::price_board::AccountMarkSlots {
                key,
                cell: (generation, cell),
                meta,
            }));
        }
        Some(self.account.mark_over(key, last).0)
    }

    /// Which concept the account mark of `key` is ([`Self::account_mark`]), and the core-clock ms it was written at.
    /// Exposed for tests and diagnostics; no fold formula reads it.
    pub fn account_mark_provenance(&self, key: InstrumentKey) -> Option<(crate::MarkSource, i64)> {
        match self.price_board.cell(key).and_then(|c| c.last) {
            Some(last) => {
                let (_, source, at) = self.account.mark_over(key, last);
                Some((source, at))
            }
            None => self.account.mark_provenance(key),
        }
    }

    /// Every `instrument -> account mark` pair ([`Self::account_mark`]), in the order the keys first took a price (the
    /// account slot's insertion order): the published `CoreSnapshot::marks` and the journal `Snapshot`'s.
    pub fn account_marks(&self) -> impl Iterator<Item = (InstrumentKey, f64)> + '_ {
        self.account.marks_iter().map(|(key, px)| {
            let last = self.price_board.cell(*key).and_then(|c| c.last);
            (*key, last.map_or(*px, |last| self.account.mark_over(*key, last).0))
        })
    }

    /// Refill the dense valuation table (`Engine::valuation_slots`) when a position, a board cell or a contract value
    /// appeared or moved since it was filled: one comparison when nothing did. Each position's cell and value are then
    /// looked up by handle ONCE, in the positions' order, so the equity walks that follow read arrays. A walk never
    /// fills it, and reads none of it that does not still stand (a stale table sends a walk to the law: the same
    /// answer, dearer).
    ///
    /// EVERY WRITER of what its key reads syncs its own, right after the write, and nothing syncs per bar:
    /// - a board CELL made, or found again after the layout moved (`crate::price_board`'s "Every write that makes a
    ///   cell says so"): [`Self::write_bar_close`] when its kept index did not stand, [`Self::write_last_price`] and
    ///   [`Self::write_last_price_slot`] when they made the cell, and each caller of a by-key board setter when the setter says it made one (the fill fold's
    ///   `mark_price`, [`Self::apply_snapshot`]'s marks, `vike_core`'s market-lane drain, mirrors and fan-outs); a
    ///   cell FORGOTTEN: [`Self::unadmit_symbol`]. The one exception is [`Self::write_tick`] (its doc says why): a
    ///   tick lane's cell joins the table at the next fill or other writer;
    /// - a POSITION row: the fill fold where a strategy reads the equity after the fill (`collect_applied_fills`; a
    ///   core with no mount reads its equity only on cold paths, which the law answers the same),
    ///   [`Self::apply_snapshot`], a restore ([`Self::from_snapshot`], [`Self::restore_runtime_state`]);
    /// - a CONTRACT VALUE (`Account::values_epoch`): an admission ([`Self::admit_symbol`], [`Self::unadmit_symbol`],
    ///   [`Self::declare_mount_quote_currency`], [`Self::admit_quote_rate`]) and a restore.
    #[inline]
    pub fn sync_valuation_slots(&mut self) {
        let key = (
            self.account.positions.len(),
            self.price_board.slot_key(),
            self.account.values_epoch(),
        );
        if key != self.valuation_key {
            self.refill_valuation_slots(key);
        }
    }

    /// [`Self::sync_valuation_slots`]'s refill, out of line: it runs when something changed, not per bar.
    #[cold]
    #[inline(never)]
    fn refill_valuation_slots(&mut self, key: (usize, (usize, u64), u64)) {
        self.valuation_slots.clear();
        for ((instrument, _side), _) in self.account.positions.iter() {
            self.valuation_slots.push(ValuationSlot {
                key: *instrument,
                cell: self.price_board.cell_index(*instrument),
                value: self.account.contract_value_of_key(instrument.symbol),
            });
        }
        self.valuation_key = key;
    }

    /// The valuation slots a walk may read now: all of them while the board's cells and the contract values are as
    /// they were when the table was filled, else none (every position is then looked up by handle).
    #[inline]
    fn valuation_slots_now(&self) -> &[ValuationSlot] {
        let (_, cells, values) = self.valuation_key;
        if cells == self.price_board.slot_key() && values == self.account.values_epoch() {
            &self.valuation_slots
        } else {
            &[]
        }
    }

    /// Position `i`'s price-board cell and contract value: its slot's when the slot is the position's (its key, by
    /// handle), else looked up by handle. The same answer either way, as a slot is what that lookup answered.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    fn position_inputs(
        &self,
        slots: &[ValuationSlot],
        i: usize,
        key: InstrumentKey,
    ) -> (Option<&PriceBoardCell>, vike_model::ContractValue) {
        if let Some(slot) = slots.get(i)
            && slot.key == key
        {
            return (slot.cell.and_then(|at| self.price_board.cell_at(at)), slot.value);
        }
        (self.price_board.cell(key), self.account.contract_value_of_key(key.symbol))
    }

    /// Mode-aware equity with every open position priced through the resolver (mark ->
    /// side-aware quote -> last -> bar-close -> Missing). Cold publish path only
    /// (`vike_core::snapshot::build`); NOT the per-message fold. A `Missing` resolution contributes
    /// 0.0 unrealized (`equity_all`'s silent zero for an unmarked position) and is counted in
    /// `missing` for the GUI badge and `trade health`, when the position is OPEN: a FLAT row (size 0,
    /// what a closed position leaves behind) has nothing to value, so it is not counted, as in
    /// [`Self::missing_marks`]; its `per_position` entry, the unrealized fold and the equity are
    /// the same either way. Pure `&self`: warn-once tracking (`PriceBoard::note`) is the cold
    /// sampler's.
    ///
    /// The fold law and the mode expression are `Account::equity_all`'s, so an all-`Missing` run
    /// is bit-identical to `equity_all`.
    pub fn resolve_equity(
        &self,
        seed: f64,
        config: &crate::price_board::PriceBoardConfig,
    ) -> crate::price_board::PriceBoardEquity {
        use crate::price_board::{PriceBoardEquity, PriceBoardPosition};
        let mut per_position = Vec::with_capacity(self.account.positions.len());
        let mut missing = 0u32;
        let slots = self.valuation_slots_now();
        for (i, ((key, _side), entry)) in self.account.positions.iter().enumerate() {
            let (unrealized, mark_source) =
                self.resolve_position_unrealized(slots, i, *key, entry, config);
            if mark_source.is_none() && entry.size != 0.0 {
                missing += 1;
            }
            per_position.push(PriceBoardPosition { unrealized, mark_source });
        }
        // SAME fold law as Account::equity_all: Neumaier (compensated_sum), in insertion order.
        let unrealized_total =
            vike_math::summation::compensated_sum(per_position.iter().map(|p| p.unrealized));
        let equity = self.mode_equity(seed, unrealized_total, config, true);
        PriceBoardEquity { equity, unrealized_total, missing, per_position }
    }

    /// **The factor that turns a COIN LEDGER's money into the account's currency** (decision 0258, 0183's one
    /// factor `r`): the account-currency value of ONE settle coin, which is the mounted inverse contract's own
    /// price. `None` for every engine that is not a coin ledger (one `Option` test), so its readers keep the
    /// figure as it is. For one: the resolver's price of the mounted contract, else the account's last mark of
    /// it (a restore brings that back), else `0.0`: an unpriced coin counts NOTHING, so the margin lane denies
    /// an opening (fail closed) and the margin call finds no priced position to act on. Nothing hashed reads
    /// it (the coin books come from fill prices), so no rate is journaled. Cold: per publish, order and sweep.
    #[inline]
    pub fn coin_rate(&self, config: &crate::price_board::PriceBoardConfig) -> Option<f64> {
        let key = self.account.coin_key()?;
        let px = self.resolved_position_price(key, 1.0, config).or_else(|| self.account_mark(key));
        Some(px.filter(|p| p.is_finite() && *p > 0.0).unwrap_or(0.0))
    }

    /// **The one product that turns this engine's booked money into the account's currency** (decision 0258): a COIN
    /// LEDGER's amount times [`Self::coin_rate`], any other engine's amount as it is. The rate is read ONCE, here, so a
    /// caller valuing several fields of one engine (the publish, the sampler) pays one board read, not one per field.
    #[inline]
    pub fn account_money(
        &self,
        config: &crate::price_board::PriceBoardConfig,
    ) -> impl Fn(f64) -> f64 + Copy + use<C> {
        let coin = self.coin_rate(config);
        move |amount| coin.map_or(amount, |r| amount * r)
    }

    /// Scalar twin of [`Self::resolve_equity`] for the DECISION paths (the one-price law): the
    /// liquidation watchdog and the portfolio-snap journal read equity HERE, so an
    /// auto-liquidation acts on exactly the number the snapshot/sampler display. Same resolver
    /// chain, per-position law (`Self::resolve_position_unrealized`), `compensated_sum` fold in
    /// `positions` insertion order (bit-identical to `resolve_equity`'s) and mode expression
    /// (`Self::mode_equity`), without the display Vec. Cold/per-order/per-bar cadence only:
    /// no logging, no allocation. With an empty board it is bit-identical to
    /// `Account::equity_all(seed)`. Its walk is `Self::resolved_unrealized`'s, and every strategy step lends
    /// its figure (through [`Self::sizing_equity`]), so a run with a position open pays it per bar.
    ///
    /// ⚠ **THIS IS THE UNCAPPED FIGURE, deliberately — see [`Self::sizing_equity`].** Its callers
    /// must judge the account as it really is: `vike_core`'s `sweep_margin_call_engine`, where a
    /// smaller number LIQUIDATES, and the portfolio-snap journal, a record. Strategy `ctx.equity`
    /// and the armed margin gate read `sizing_equity`.
    #[inline]
    pub fn resolved_equity(&self, seed: f64, config: &crate::price_board::PriceBoardConfig) -> f64 {
        self.mode_equity(seed, self.resolved_unrealized(config), config, true)
    }

    /// [`Self::resolved_equity`]'s unrealized total: the per-position law (`Self::resolve_position_unrealized`) folded
    /// by `CompensatedSum`, `compensated_sum`'s own fold item for item, in `positions` order.
    ///
    /// Each position whose slot is its own and whose cell holds a fresh bar close alone (every position of a run fed
    /// bars: a backtest, a paper book on bars) is valued here, by `PriceBoard::fresh_bar_close_alone`, the law's own
    /// first answer for that cell, at its slot's contract value: the same product. The first position that is not
    /// hands the walk, with the sum so far, to [`Self::resolved_unrealized_from`], the quote walk, which hands the first
    /// position a side quote does not price to the whole law. So each position adds the number the law gives it, in
    /// the same order: the same bits.
    ///
    /// No position adds nothing: `+0.0`, the sum of nothing. ONE position is `0.0 + u`, its law's `u`:
    /// `compensated_sum`'s answer for one item, bit for bit (its one step carries `0.0`, or a NaN its total drops, and
    /// `0.0 + u` is that step's sum, `−0.0` and a NaN's bits included), so it runs no sum; its fresh bar close alone,
    /// else its fresh side quote ([`Self::quote_unrealized`], the law's own answer for that cell) is valued here in the
    /// same pass, so a run on one symbol fed quotes calls no quote walk either. Two positions or more keep the loop,
    /// its test for no position become the test for two or more. It cuts the table to the positions' length once and
    /// reads both by one index under it, so no position pays an index test (2 instr each), and the walk pays one jump
    /// more at its end when its total is finite (callgrind, 2026-12-04). A table shorter than the positions (a stale
    /// one is empty) hands every position to the quote walk at once, as its first index did. Measured and dropped on
    /// the way: the quote check in the loop's body (+197 instr/step on `core_stepper`'s `folio-core 100000 10`, +5155
    /// on `folio-core 10000 100`), a test before the table read on `IndexMap::len` (the hash table's count, not the
    /// entries the loop walks: +5 instr per walk), one on the entries before the table read (+3), and the cut table
    /// read in the positions' iterator loop (LLVM kept the index test beside the iterator's end: +3 per walk).
    /// The walk here calls nothing, so its loop keeps its state in registers.
    ///
    /// `inline(always)`: the equity walk's body, every step's strategy equity; F0 2026-12-08, this crate's and
    /// vike-paper's 17 marks made `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote.
    #[inline(always)]
    fn resolved_unrealized(&self, config: &crate::price_board::PriceBoardConfig) -> f64 {
        // the table read, then ONE test where the loop tested for no position (on the entries it walks:
        // `IndexMap::len` reads the hash table), the loop its fall-through
        let positions = self.account.positions.as_slice();
        let slots = self.valuation_slots_now();
        if positions.len() >= 2 {
            let mut unrealized = vike_math::summation::CompensatedSum::default();
            // the table cut to the positions' length (one test), and both read by one index under that length, so
            // neither read tests it; a table shorter than that (a stale one is empty) hands every position to the
            // quote walk, as its first index did
            let Some(row) = slots.get(..positions.len()) else {
                return self.resolved_unrealized_from(unrealized, slots, 0, config);
            };
            for i in 0..positions.len() {
                let Some(((key, _side), entry)) = positions.get_index(i) else {
                    return self.resolved_unrealized_from(unrealized, slots, i, config);
                };
                let Some(u) = self.bar_close_unrealized(row, i, *key, entry, config.bar_max_age_ms)
                else {
                    return self.resolved_unrealized_from(unrealized, slots, i, config);
                };
                debug_assert_eq!(
                    u.to_bits(),
                    self.resolve_position_unrealized(slots, i, *key, entry, config).0.to_bits(),
                    "position {i}'s bar close valued off the law"
                );
                unrealized.add(u);
            }
            return unrealized.total();
        }
        let Some(((key, _side), entry)) = positions.get_index(0) else {
            return 0.0;
        };
        let u = match self.bar_close_unrealized(slots, 0, *key, entry, config.bar_max_age_ms) {
            Some(u) => u,
            None => match self.quote_unrealized(slots, 0, *key, entry, config) {
                Some(u) => u,
                None => return self.resolved_unrealized_law(Default::default(), slots, 0, config),
            },
        };
        debug_assert_eq!(
            u.to_bits(),
            self.resolve_position_unrealized(slots, 0, *key, entry, config).0.to_bits(),
            "the one position's bar close or side quote valued off the law"
        );
        0.0 + u
    }

    /// [`Self::resolved_unrealized`] from position `from` on, `sum` holding every position before it: a position whose
    /// slot is its own and whose cell holds no mark and a fresh quote on its side (a run or a paper book fed quotes) is
    /// valued by that quote ([`Self::quote_unrealized`], the law's own answer for that cell) in a loop that calls
    /// nothing, as the bar-close walk's; the first position it does not price hands the walk, with the sum so far, to
    /// [`Self::resolved_unrealized_law`]. So each position adds the number the law gives it, in the same order: the
    /// same bits, and a debug build checks each in-line answer against the law. Out of line: a board holding quotes,
    /// trades or marks (a live engine, a tick run) and a slot that is not the position's come here with two positions
    /// or more, never a run fed bars alone.
    #[cold]
    #[inline(never)]
    fn resolved_unrealized_from(
        &self,
        mut sum: vike_math::summation::CompensatedSum,
        slots: &[ValuationSlot],
        from: usize,
        config: &crate::price_board::PriceBoardConfig,
    ) -> f64 {
        for (i, ((key, _side), entry)) in self.account.positions.iter().enumerate().skip(from) {
            let Some(u) = self.quote_unrealized(slots, i, *key, entry, config) else {
                return self.resolved_unrealized_law(sum, slots, i, config);
            };
            debug_assert_eq!(
                u.to_bits(),
                self.resolve_position_unrealized(slots, i, *key, entry, config).0.to_bits(),
                "position {i}'s side quote valued off the law"
            );
            sum.add(u);
        }
        sum.total()
    }

    /// [`Self::resolved_unrealized_from`] from position `from` on, the first one no fresh side quote prices (or the one
    /// position neither a fresh bar close alone nor a fresh side quote prices): the whole per-position law for it, and
    /// for every later one its side quote where that answers, else the law. Its own function because the law's frame
    /// (the price config spilled to the stack, the saved registers) cost a tick run ~170 instr per walk while the quote
    /// loop lived here; only a position no in-line answer prices pays it.
    #[cold]
    #[inline(never)]
    fn resolved_unrealized_law(
        &self,
        mut sum: vike_math::summation::CompensatedSum,
        slots: &[ValuationSlot],
        from: usize,
        config: &crate::price_board::PriceBoardConfig,
    ) -> f64 {
        for (i, ((key, _side), entry)) in self.account.positions.iter().enumerate().skip(from) {
            let u = match self.quote_unrealized(slots, i, *key, entry, config) {
                Some(u) => {
                    debug_assert_eq!(
                        u.to_bits(),
                        self.resolve_position_unrealized(slots, i, *key, entry, config).0.to_bits(),
                        "position {i}'s side quote valued off the law"
                    );
                    u
                }
                None => self.resolve_position_unrealized(slots, i, *key, entry, config).0,
            };
            sum.add(u);
        }
        sum.total()
    }

    /// Position `i`'s unrealized PnL when its slot is its own and its cell holds no mark the walk reads and a FRESH
    /// quote on its side (`PriceBoard::fresh_side_quote_unmarked`): [`Self::resolve_position_unrealized`]'s answer for
    /// it, the slot's contract value times the move from the average. `None` for every other position.
    ///
    /// `inline(always)`: the equity walk's quote rung, once a position; F0 2026-12-08, this crate's and vike-paper's
    /// 17 marks made `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote.
    #[inline(always)]
    fn quote_unrealized(
        &self,
        slots: &[ValuationSlot],
        i: usize,
        key: InstrumentKey,
        entry: &crate::account::PositionEntry,
        config: &crate::price_board::PriceBoardConfig,
    ) -> Option<f64> {
        let slot = slots.get(i)?;
        if slot.key != key {
            return None;
        }
        let cell = self.price_board.cell_at(slot.cell?)?;
        let is_long = entry.size >= 0.0;
        let (px, _) = PriceBoard::fresh_side_quote_unmarked(cell, is_long, self.now_ms, config)?;
        Some(slot.value.unrealized_pnl(entry.average_price, px, entry.size))
    }

    /// Position `i`'s unrealized PnL when its slot is its own and its cell holds a FRESH bar close alone
    /// (`PriceBoard::fresh_bar_close_alone`): [`Self::resolve_position_unrealized`]'s answer for it, the slot's contract
    /// value times the move from the average. `None` for every other position.
    ///
    /// `inline(always)`: the equity walk's bar-close rung, once a position; F0 2026-12-08, this crate's and
    /// vike-paper's 17 marks made `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick
    /// +20/quote.
    #[inline(always)]
    fn bar_close_unrealized(
        &self,
        slots: &[ValuationSlot],
        i: usize,
        key: InstrumentKey,
        entry: &crate::account::PositionEntry,
        bar_max_age_ms: Option<i64>,
    ) -> Option<f64> {
        let slot = slots.get(i)?;
        if slot.key != key {
            return None;
        }
        let cell = self.price_board.cell_at(slot.cell?)?;
        let (px, _) = PriceBoard::fresh_bar_close_alone(cell, self.now_ms, bar_max_age_ms)?;
        Some(slot.value.unrealized_pnl(entry.average_price, px, entry.size))
    }

    /// **THE one answer to "what equity may this engine size and admit against"** —
    /// [`Self::resolved_equity`] capped by [`vike_model::RiskLimits::max_sizing_equity`]. With no
    /// ceiling armed (`None`, the default: no `policy.sizing_equity_max` row) it is BIT-IDENTICAL
    /// to `resolved_equity`, except on a COIN LEDGER that has adopted its wallet: that one is first capped at
    /// its seed held in coin plus its own PnL ([`Self::cap_at_coin_seed`]), and the ceiling then applies to
    /// what is left, so the lower of the two wins.
    ///
    /// # Why a second resolver rather than a cap inside the first
    ///
    /// The cap is not uniformly safe. Under [`crate::BalanceMode::Authoritative`] resolved equity
    /// is the venue wallet plus PnL, and the wallet is the venue's number for the WHOLE account
    /// the credentials open, so a third party's deposit or withdrawal on a shared account moves it.
    /// Capping it is:
    ///
    /// * **conservative** for anything that SPENDS against equity — a percent-of-equity sizer buys
    ///   fewer units, the pre-trade margin lane admits less — and
    /// * **destructive** for anything that judges SOLVENCY against it: the margin-call sweep reads
    ///   equity as the collateral backing open positions, so a capped figure makes a healthy
    ///   account look under-margined and it LIQUIDATES.
    ///
    /// Two named resolvers make each call site state which side it is on.
    ///
    /// # The consumers, and which side each is on
    ///
    /// **ACTING (they read this method, capped):**
    ///
    /// * the pre-trade gate's margin lane — `risk_context`'s `equity` field, which
    ///   `vike_risk::RiskGate`'s `check_inner` buying-power comparison judges against;
    /// * the COMBO gate's per-leg equity — `vike_core`'s `apply/combo.rs`;
    /// * the published `free_buying_power` — `vike_core`'s `snapshot::build`, through [`Self::cap_at_coin_seed`] and
    ///   [`Self::cap_sizing_equity`] on the equity it already resolved, so the number shown is the one the gate
    ///   spends against;
    /// * every strategy context — `vike_core`'s `strategy_drive.rs` builds `LiveBroker::equity`,
    ///   which `LiveBroker::order_target_percent` multiplies through
    ///   `vike_model::ContractValue::units_worth` and `vike-rhai` hands Rhai strategies as
    ///   `ctx.equity()`;
    /// * the fold's per-fill `AppliedFill::equity_after` (`Strategy::on_fill`'s `ctx.equity`),
    ///   [`Self::resolved_equity`] since the owner's ruling of 2026-11-15 (it was `Account::equity_all`, the
    ///   account slot's mid), capped through the same two (`Engine::equity_after_fill`, which is this method at
    ///   the engine's own seed and price config). ⚠ No count is written here on purpose:
    ///   `git grep -n 'equity:' -- crates/vike-core/src/runtime` plus this site is the derivation.
    ///
    /// **REPORT-ONLY or SOLVENCY (they read [`Self::resolved_equity`], uncapped, deliberately):**
    ///
    /// * the margin-call sweep — it must see the real collateral;
    /// * the equity SAMPLER and the portfolio-snap journal (`vike_core`'s `timers.rs`),
    ///   `CoreSnapshot`/`Portfolio` display and `vike-tradehub`'s book summary — observations of
    ///   the account, which must not read the operator's ceiling back as the account;
    /// * the DRAWDOWN latch reads neither: it is on `capital_base + resolved_own_pnl`
    ///   (`vike_core`'s `sweep_drawdown_latch` argues why), untouched by this ceiling.
    ///
    /// Cold/per-order/per-bar cadence only, like the method it wraps.
    pub fn sizing_equity(&self, seed: f64, config: &crate::price_board::PriceBoardConfig) -> f64 {
        let equity = self.resolved_equity(seed, config);
        self.cap_sizing_equity(self.cap_at_coin_seed(equity, seed, self.coin_rate(config)))
    }

    /// **A COIN LEDGER sizes from its starting capital, never from the venue's wallet** (decision 0258, the
    /// owner's ruling of 2026-11-15 on its second question): the gather of [`vike_risk::coin_seed_capped_equity`],
    /// the rule (decision 0322). Once the wallet is adopted (`Authoritative`) the equity is the whole coin wallet in
    /// dollars (the CI box's deribit demo: 100 BTC), so it is capped at the seed held in coin ([`Self::coin_seed`] at
    /// `rate`; `seed` itself until the core's first priced risk pass converts it) plus this engine's own PnL. `rate`
    /// is `None` for an engine that is no coin ledger, which, like a `Delta` coin ledger, gets `equity` verbatim.
    /// Applied before [`vike_model::RiskLimits::max_sizing_equity`] at every acting site ([`Self::sizing_equity`]'s
    /// list).
    #[inline]
    #[must_use]
    pub fn cap_at_coin_seed(&self, equity: f64, seed: f64, rate: Option<f64>) -> f64 {
        // no coin ledger: nothing else is read, as before the rule moved (the per-fill path)
        let Some(rate) = rate else { return equity };
        self.coin_ledger_seed_cap(equity, seed, rate)
    }

    /// [`Self::cap_at_coin_seed`]'s coin-ledger half. Out of line, so the fold that inlines the cap carries one
    /// `Option` test for every other engine: inline, this block moved the fold's register spills onto its per-step
    /// path (F0 folio-core 100 000 10 idle +0.98 instr/step).
    #[cold]
    #[inline(never)]
    fn coin_ledger_seed_cap(&self, equity: f64, seed: f64, rate: f64) -> f64 {
        let a = &self.account;
        vike_risk::coin_seed_capped_equity(
            equity,
            rate,
            a.balance_mode == crate::BalanceMode::Authoritative,
            seed,
            self.coin_seed,
            // the coin the wallet holds beyond this engine's own realized, commissions and funding
            || {
                let own_coin = a.realized_pnl - a.commissions_paid + a.funding_paid;
                a.balance + a.realized_since_balance_sync() - own_coin
            },
        )
    }

    /// The CAPPED per-fill `AppliedFill::equity_after` (`Strategy::on_fill`'s `ctx.equity`): [`Self::sizing_equity`]
    /// at the engine's own seed and price config, so it is RESOLVER-priced (owner, 2026-11-15: a long at the bid, a
    /// short at the ask, never the account slot's mid) and capped by the coin seed and the ceiling like every other
    /// acting site.
    #[inline]
    pub(super) fn equity_after_fill(&self) -> f64 {
        self.sizing_equity(self.equity_seed, &self.price_config)
    }

    /// **Hold `seed` in this COIN LEDGER's settle coin and say what it is worth now** (decision 0258): the first
    /// call that can price the coin ([`Self::coin_rate`]) converts it into [`Self::coin_seed`], and every call
    /// values that coin at today's rate. `None` (nothing converted) for an engine that is no coin ledger and for
    /// an unpriced coin. Cold: `vike_core`'s risk passes (`hold_coin_seeds`, latch or not, and the latch's
    /// `revalue_coin_seeds`).
    pub fn hold_seed_in_coin(
        &mut self,
        seed: f64,
        config: &crate::price_board::PriceBoardConfig,
    ) -> Option<f64> {
        let rate = self.coin_rate(config).filter(|r| *r > 0.0)?;
        Some(*self.coin_seed.get_or_insert(seed / rate) * rate)
    }

    /// Apply [`vike_model::RiskLimits::max_sizing_equity`] to an already-resolved equity — the ONE
    /// place the ceiling is applied, so [`Self::sizing_equity`] and the fold's
    /// `AppliedFill::equity_after` cannot disagree. `None` returns the figure verbatim
    /// (bit-identical, not `min`'d against an infinity).
    #[inline]
    #[must_use]
    pub fn cap_sizing_equity(&self, equity: f64) -> f64 {
        vike_risk::capped_equity(self.gate.limits.max_sizing_equity, equity)
    }

    /// **This engine's OWN profit and loss** — resolver-priced, and the one equity-shaped scalar
    /// with NO account balance level in it. The sibling of [`Self::resolved_equity`] (same
    /// resolver chain, per-position law, `compensated_sum` fold order and cold-path cadence), differing
    /// only in what it is denominated against.
    ///
    /// ```text
    /// resolved_equity  = seed + balance + realized − ... + unrealized   (Delta)
    ///                  = balance + unrealized + realized since the sync + paid at the sync (Authoritative)
    /// resolved_own_pnl = realized − commissions_paid + funding_paid + unrealized  (BOTH modes)
    /// ```
    ///
    /// ⚠ **`balance` is the term that makes equity unusable as a risk measure on a live venue.**
    /// Under [`crate::BalanceMode::Authoritative`] it is the venue's wallet for the WHOLE ACCOUNT
    /// the credentials open ([`crate::Account::apply_account_state`] sets it ABSOLUTELY), so a
    /// third party's deposit or withdrawal on a SHARED account moves `resolved_equity` by the full
    /// amount while this daemon did nothing.
    ///
    /// Every term here is written ONLY by this engine's own activity — `Account::apply_fill` /
    /// `apply_liquidation` (via `Account::fold`) write `realized_pnl` and `commissions_paid`,
    /// `apply_funding` writes `funding_paid`, and the positions are this engine's;
    /// `apply_account_state` (`balance` / `balances_by_asset` / `balance_mode` /
    /// `realized_pnl_at_balance_sync`) touches NONE of them. So this scalar is mode-BLIND: it does
    /// not step when a venue frame flips the account from `Delta` to `Authoritative` mid-session.
    ///
    /// SIGNS: `commissions_paid` is a signed cost (`> 0` paid, `< 0` maker rebate) and is SUBTRACTED;
    /// `funding_paid` is a signed cashflow (`> 0` received, `< 0` paid — see
    /// [`crate::Account::apply_funding`]) and is ADDED. On a `Delta` account this makes
    /// `seed + resolved_own_pnl` equal `resolved_equity` exactly, because `balance` there is
    /// precisely `−commissions_paid + funding_paid` accumulated from the same events.
    ///
    /// A forced-close fee (`Account::apply_liquidation`) is accrued into `commissions_paid` with the same
    /// sign and conversion as a trade commission, so it is counted here and the `Delta` identity
    /// above holds across a liquidation (it was a declared residual until 0.1.97, when `commissions_paid`
    /// took the commission; `docs/decisions/0021-python-oracle-retired-vike-is-the-reference.md`'s third
    /// instance carries the parity fence).
    ///
    /// ⚠ **A STOPPED account is a tombstone and this counts it, for the life of the process.**
    /// `crates/vike-core/src/runtime/cold/account_change.rs`'s `stop_engine_hot` keeps the engine in the list,
    /// so a stop is a ZERO step for `crates/vike-core/src/runtime/cold/risk.rs`'s
    /// `sweep_drawdown_latch` and for the published curve (a loss is never forgiven by stopping the
    /// account). The price: if the account starts again and its new engine ADOPTS the venue position
    /// (`hybrid`/`synthesize`/an operator confirm; the default `quarantine` adopts nothing), the position
    /// is counted by BOTH engines. That over-count is the known, FAIL-SAFE direction (the latch fires
    /// earlier, never later);
    /// `crates/vike-core/src/runtime/tests/safe_state/drawdown_latch/own_pnl.rs`'s
    /// `a_stopped_engine_stays_in_the_curve_and_an_adoption_counts_twice` pins it. A design that removes the over-count must meet three requirements, each learned from a
    /// reviewed attempt that was withdrawn because it failed them:
    ///
    /// 1. **Never count a position ZERO times.** Deciding "the running engine holds it" by KEY alone is
    ///    wrong: a restarted engine that starts flat and then buys one lot under the same key hides the
    ///    tombstone's real loss (partial size, or the opposite sign, drops a position the venue still
    ///    holds). The tombstone's copy may be dropped only for the SAME sign and a size at least as
    ///    large, and only when the position was ADOPTED from the venue (an explicit "adopted by
    ///    reconcile" flag on the position), never because the key merely exists.
    /// 2. **A stop of an engine that had adopted a position is not a zero step** unless the adoption is
    ///    rebased: dropping the copy at the stop moves the curve with no market move.
    /// 3. **The successor's copy must be COUNTED and PRICED** before the tombstone's is dropped: a
    ///    `Missing` price counts zero, and a price-only engine or one on another network is excluded
    ///    from the sum. Any later engine of the key covers an earlier tombstone, not only the nearest.
    pub fn resolved_own_pnl(&self, config: &crate::price_board::PriceBoardConfig) -> f64 {
        let slots = self.valuation_slots_now();
        let unrealized_total = vike_math::summation::compensated_sum(
            self.account.positions.iter().enumerate().map(|(i, ((key, _side), entry))| {
                self.resolve_position_unrealized(slots, i, *key, entry, config).0
            }),
        );
        self.own_pnl(unrealized_total, config)
    }

    /// A gone holding's PnL at the resolver's price, as an unrealized total values it (by handle: no slot index):
    /// `Account::gone_pnl` of [`Self::resolve_position_unrealized`]. Cold and out of line: the `Authoritative` arm of
    /// [`Self::mode_equity`], which every equity reader inlines.
    #[cold]
    #[inline(never)]
    fn resolved_gone_pnl(&self, config: &crate::price_board::PriceBoardConfig) -> f64 {
        self.account.gone_pnl(|(key, _), entry| {
            self.resolve_position_unrealized(&[], 0, *key, entry, config).0
        })
    }

    /// `Account::equity_all`'s mode-aware seed expression, verbatim:
    /// delta = [`crate::account::delta_equity`] (seed + balance + realized + unrealized);
    /// authoritative = `Account::authoritative_equity` (with the holdings the venue's figure paid for, taken when the
    /// figure landed: one field read, no walk).
    /// A COIN LEDGER's coin is valued at [`Self::coin_rate`] (`Account::coin_equity`, decision 0258).
    ///
    /// The `Authoritative` arm is a `std::hint::cold_path`: a backtest's and a paper book's equity is `Delta`, and this
    /// read is inlined into the per-moment fold. Unhinted, the arm's one more term moved the fold's block layout and
    /// spills (`fold_run_moment_plain`: F0's `folio-core` rows +0.40 and +0.85 instr/bar), and out of line its call
    /// cost the `--idle` rows 6 instr/bar (2026-12-22).
    ///
    /// The arm's gone PnL is [`Self::resolved_gone_pnl`]'s when `walk_gone`, else `0.0` (`Account::gone_pnl`'s own
    /// answer with no shortfall open), so a caller that knows none is open makes the arm call nothing
    /// (`Engine::fill_equity_at` and `Engine::empty_book_equity`, inlined into the per-moment fold: the walk's call there
    /// cost a Delta book's plain moment 7 instr/bar, F0 2026-12-23). A `bool` constant at each call site, not a closure:
    /// generic over one, the `resolved_equity` copy stayed out of line (`core 1000000` +1 037 620, callgrind 2026-12-23).
    ///
    /// `inline(always)`: every reader inlined it until the registry became generic over its table (decision 0317's
    /// amendment of 2026-12-28); then one copy stayed out of line, 20 instructions a call (F0 2026-12-28, callgrind:
    /// `sampled-core 1000000 market` +10/order, `xv-core` +12/fill).
    #[inline(always)]
    fn mode_equity(
        &self,
        seed: f64,
        unrealized_total: f64,
        config: &crate::price_board::PriceBoardConfig,
        walk_gone: bool,
    ) -> f64 {
        if let Some(rate) = self.coin_rate(config) {
            return self.account.coin_equity(seed, unrealized_total, rate);
        }
        if self.account.balance_mode == crate::BalanceMode::Authoritative {
            std::hint::cold_path();
            let gone_pnl = if walk_gone { self.resolved_gone_pnl(config) } else { 0.0 };
            self.account.authoritative_equity(unrealized_total, gone_pnl)
        } else {
            crate::account::delta_equity(
                seed,
                self.account.balance,
                self.account.realized_pnl,
                unrealized_total,
            )
        }
    }

    /// The MODE-BLIND own-PnL expression [`Self::resolved_own_pnl`] documents (no term in it is
    /// written by an authoritative balance sync). Beside [`Self::mode_equity`] so the two are read
    /// together: the omitted `seed + balance` is the account LEVEL. The term order is fixed so
    /// [`crate::Portfolio::pnl_total`] (the same four published `VenueBlock` fields) is
    /// bit-identical; a COIN LEDGER's three coin terms are each valued by [`Self::account_money`] first, the
    /// products the published fields carry (decision 0258), so the identity holds for it too.
    #[inline]
    fn own_pnl(&self, unrealized_total: f64, config: &crate::price_board::PriceBoardConfig) -> f64 {
        let usd = self.account_money(config);
        let a = &self.account;
        usd(a.realized_pnl) - usd(a.commissions_paid) + usd(a.funding_paid) + unrealized_total
    }
}

/// **A resting order's OWN price, for the exposure sum when its symbol has no market price**
/// ([`Engine::resolved_account_exposure_excluding`]): the limit (or, with none, the trigger) of a
/// LIMIT, STOP, STOP-LIMIT or TAKE-PROFIT order ([`vike_model::OrderRequest::stated_price`]). `None` for a
/// MARKET order (it has no price of its own), for a kind this build does not recognise, and for a price that
/// is not a finite positive number: those stay unpriced, and the sum fails closed for them. The market's price
/// is always read first; this is the fallback of the closed market.
pub(super) fn resting_own_price(request: &vike_model::OrderRequest) -> Option<f64> {
    use vike_model::OrderType::{Limit, Stop, StopLimit, TakeProfit};
    matches!(request.order_type, Limit | Stop | StopLimit | TakeProfit)
        .then(|| request.stated_price())
        .flatten()
}
