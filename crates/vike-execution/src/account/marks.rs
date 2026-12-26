//! The account mark slot: its one writer (`set_mark_from`), ownership windows, read accessors, and the same law at
//! READ over an engine's board cell (`mark_over`, decision 0309 as amended 2026-12-02).

use super::{Account, MarkSource};
use vike_marketdata::Symbol;
use vike_model::{InstrumentKey, Venue};

impl Account {
    /// THE ONLY WRITER of the account mark slot (with [`Self::set_mark_from_key`], its door for a typed
    /// key: one guard, one law, one write). `venue` is the writer's own typed venue and `symbol` the name as TEXT, so
    /// a write of the symbol the last one found compares one text and interns nothing. `src` names the price CONCEPT
    /// and `now_ms` is
    /// the CORE clock (never a venue event time — see below); the precedence law documented on
    /// [`MarkSource`] is applied here so no caller can forget it. Returns whether the write
    /// landed, so a caller that wants to observe the law can (nothing on the hot path does).
    ///
    /// ONE CLOCK ON PURPOSE. Ownership is aged against the core clock on BOTH sides — the stored
    /// entry is stamped with the `now_ms` of its own write, not the venue's event time. Venue event
    /// times (right for the `PriceBoard`) are NOT comparable across feeds (binance `E`, okx a row
    /// `ts`, hyperliquid none), and aging one against the core clock would make a venue lagging
    /// more than the owner's window look permanently stale, handing the slot to candle closes
    /// forever.
    pub fn set_mark_from(
        &mut self,
        venue: Venue,
        symbol: &str,
        px: f64,
        src: MarkSource,
        now_ms: i64,
    ) -> bool {
        // HOSTILE-VENUE GUARD. As THE only writer of this slot, one check covers every producer —
        // a fill's `mark_price`, the market-data mark lane, bar closes, trade ticks, reconcile
        // marks. A non-finite mark is silently corrosive: `unrealized_of_key` multiplies it into
        // equity, so ONE poisoned slot makes `equity_all` NaN, and the RiskGate's margin lane then
        // compares against NaN — every comparison FALSE, so the account reads as unconstrained.
        //
        // ⚠ A `px > 0.0` test is NOT this check (several callers have one): it excludes NaN and
        // -inf, but `+inf > 0.0` is TRUE, and +inf is just as poisonous (`inf * 0.0 == NaN`).
        // Rejecting returns `false`, the "write did not land" answer every caller tolerates.
        //
        // ZERO AND NEGATIVE ARE REFUSED TOO, so the two tests are BOTH needed: a finite `0.0` would
        // replace a good mark with one the gate prices every market order at (notional zero: every
        // cap passes) and make the account slot read "priced" while the board (whose `live` guard
        // drops it) reads "missing". The board refuses the same values; the slot now agrees with it.
        if !(px.is_finite() && px > 0.0) {
            return false;
        }
        // The symbol the last write found is its own key: no intern. Any other is interned (`Copy`, no allocation).
        let key = match self.mark_hot {
            Some((key, ..)) if key.venue == venue && key.symbol.as_str() == symbol => key,
            _ => InstrumentKey { venue, symbol: Symbol::from(symbol) },
        };
        self.write_mark(key, px, src, now_ms)
    }

    /// [`Self::set_mark_from`] for a caller that holds the typed key (an engine's venue mark door, a fill):
    /// the same guard and law, the key found by handle (the last write's two indices when it is that key, else
    /// the maps' lookup by the key's hash). No text is read.
    pub fn set_mark_from_key(
        &mut self,
        key: InstrumentKey,
        px: f64,
        src: MarkSource,
        now_ms: i64,
    ) -> bool {
        if !(px.is_finite() && px > 0.0) {
            return false;
        }
        self.write_mark(key, px, src, now_ms)
    }

    /// **The cold step of an engine's price that is no venue mark** (`vike_execution::Engine::write_bar_close`,
    /// `write_tick`, `write_last_price`): the board's cell holds the price itself (`crate::price_board::LastPrice`),
    /// and the slot keeps only the key's PLACE, the order the keys first took a price in, which the published
    /// `CoreSnapshot::marks` and a journal `Snapshot` list them in. A key the slot holds is left as it is; a new one
    /// is put last with this first write's price, source and core clock, as the write would have put it (no owner
    /// holds a key the slot does not hold). Called when the cell held no last price before, so once per key and once
    /// after each venue mark. Cold.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_mark_key(
        &mut self,
        key: InstrumentKey,
        px: f64,
        src: MarkSource,
        now_ms: i64,
    ) {
        if !self.marks.contains_key(&key) {
            self.marks.insert(key, px);
            self.mark_meta.insert(key, (src, now_ms));
        }
    }

    /// **The account mark of `key` once its engine's board cell holds `last`**, a price that is no venue mark written
    /// since the slot's last venue mark, at the latest core clock `last.at` of those writes (the `price_board` module
    /// doc's "One price, one store"): `MarkSource`'s law in closed form. A write is dropped while a fresh venue mark owns
    /// the slot, and once one lands every later one does (the slot is then no venue mark's), so `last` is the mark
    /// unless the slot holds a venue mark whose window covers EVERY write of `last` (`last.at` is the latest); the
    /// same comparison [`Self::set_mark_from`] makes per write, on the core clock. Returns the price, its source and
    /// its core-clock time.
    pub(crate) fn mark_over(
        &self,
        key: InstrumentKey,
        last: crate::price_board::LastPrice,
    ) -> (f64, MarkSource, i64) {
        self.mark_over_owner(key, last, self.mark_meta.get(&key).copied())
    }

    /// [`Self::mark_over`] with `key`'s provenance entry read at `at`, an index [`Self::mark_meta_index`] answered
    /// (`Engine::account_mark_kept`): `None` when the entry there is no longer `key`'s (a forgotten key moves the later
    /// ones down), so no hash is taken for a key whose index stands.
    #[inline]
    pub(crate) fn mark_over_at(
        &self,
        key: InstrumentKey,
        last: crate::price_board::LastPrice,
        at: usize,
    ) -> Option<(f64, MarkSource, i64)> {
        let (&held, &owner) = self.mark_meta.get_index(at)?;
        (held == key).then(|| self.mark_over_owner(key, last, Some(owner)))
    }

    /// Where `key`'s provenance entry sits in the slot, `None` while it holds none: kept by a caller that reads the mark
    /// again by index ([`Self::mark_over_at`]).
    pub(crate) fn mark_meta_index(&self, key: InstrumentKey) -> Option<usize> {
        self.mark_meta.get_index_of(&key)
    }

    /// `MarkSource`'s law over `key`'s provenance entry `owner` ([`Self::mark_over`]'s): the one body both doors run.
    #[inline]
    fn mark_over_owner(
        &self,
        key: InstrumentKey,
        last: crate::price_board::LastPrice,
        owner: Option<(MarkSource, i64)>,
    ) -> (f64, MarkSource, i64) {
        // the venue mark's own price is read only when it holds: a run with no venue mark pays one lookup
        match owner {
            Some((source, at)) if self.owner_holds(Some((source, at)), last.at) => {
                (self.marks.get(&key).copied().unwrap_or(last.px), source, at)
            }
            _ => (last.px, last.source, last.at),
        }
    }

    /// The law and the write at two indices that hold the key: [`Self::write_mark_found`]'s `Some` arm, in line.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    fn write_mark_kept(
        &mut self,
        at_mark: usize,
        at_meta: usize,
        px: f64,
        src: MarkSource,
        now_ms: i64,
    ) -> bool {
        if !src.is_venue_mark() && self.owner_holds(Some(self.mark_meta[at_meta]), now_ms) {
            return false;
        }
        self.marks[at_mark] = px;
        self.mark_meta[at_meta] = (src, now_ms);
        true
    }

    /// The precedence law for a write that is no venue mark: the slot's current `owner` (its source and the
    /// core-clock time of its write) still holds it when it is a venue mark within its ownership window.
    ///
    /// `inline(always)`: the law every mark write asks; F0 2026-12-08, this crate's and vike-paper's 17 marks made
    /// `#[inline]` together: core +20..+24/bar, folio 100 full +238.5/step, tick +20/quote.
    #[inline(always)]
    fn owner_holds(&self, owner: Option<(MarkSource, i64)>, now_ms: i64) -> bool {
        // The ownership window is keyed off the CURRENT OWNER's source. See [`MarkSource`].
        owner.is_some_and(|(owner, at)| {
            owner.is_venue_mark() && now_ms.saturating_sub(at) <= self.ownership_window(owner)
        })
    }

    /// The two indices the last write found `key` at, when it was `key` ([`Self::mark_hot`]).
    #[inline]
    fn hot_slot(&self, key: InstrumentKey) -> Option<(usize, usize)> {
        self.mark_hot
            .filter(|&(hot, _, _)| hot == key)
            .map(|(_, at_mark, at_meta)| (at_mark, at_meta))
    }

    /// The write both doors share, after the guard: the precedence law, then the slot.
    #[inline]
    fn write_mark(&mut self, key: InstrumentKey, px: f64, src: MarkSource, now_ms: i64) -> bool {
        self.write_mark_at(key, self.hot_slot(key), px, src, now_ms).0
    }

    /// The law and the write with `hint`, two indices `key` may still sit at: when both hold `key` its entries are
    /// read and written by index, with no hash; otherwise it is found (or inserted) by key. Returns whether the write
    /// landed and the key's two indices when they are known.
    #[inline]
    fn write_mark_at(
        &mut self,
        key: InstrumentKey,
        hint: Option<(usize, usize)>,
        px: f64,
        src: MarkSource,
        now_ms: i64,
    ) -> (bool, Option<(usize, usize)>) {
        let slots = hint.filter(|&(at_mark, at_meta)| {
            self.marks.get_index(at_mark).is_some_and(|(k, _)| *k == key)
                && self.mark_meta.get_index(at_meta).is_some_and(|(k, _)| *k == key)
        });
        self.write_mark_found(key, slots, px, src, now_ms)
    }

    /// The law and the write once `slots` is known: `Some` two indices that hold `key` (the hot key's write,
    /// [`Self::write_mark_kept`]), `None` when the key is to be found (or inserted) by key. Both arms judge the slot by
    /// [`Self::owner_holds`].
    #[inline]
    fn write_mark_found(
        &mut self,
        key: InstrumentKey,
        slots: Option<(usize, usize)>,
        px: f64,
        src: MarkSource,
        now_ms: i64,
    ) -> (bool, Option<(usize, usize)>) {
        match slots {
            Some((at_mark, at_meta)) => {
                (self.write_mark_kept(at_mark, at_meta, px, src, now_ms), slots)
            }
            None => {
                if !src.is_venue_mark()
                    && self.owner_holds(self.mark_meta.get(&key).copied(), now_ms)
                {
                    return (false, slots);
                }
                let (at_mark, _) = self.marks.insert_full(key, px);
                let (at_meta, _) = self.mark_meta.insert_full(key, (src, now_ms));
                self.mark_hot = Some((key, at_mark, at_meta));
                (true, Some((at_mark, at_meta)))
            }
        }
    }

    /// The ownership window a given owner source holds its slot for (see [`MarkSource`]'s
    /// "PER-SOURCE WINDOWS"). Non-venue-mark sources never own, so their window is unused.
    #[inline]
    fn ownership_window(&self, owner: MarkSource) -> i64 {
        match owner {
            MarkSource::ReconcileMark => self.reconcile_staleness_ms,
            MarkSource::VenueMark | MarkSource::BarClose | MarkSource::TradeTick => {
                self.mark_staleness_ms
            }
        }
    }

    /// The slot's mark of `key`'s instrument, if one has ever been written: one lookup by the key's hash, no text
    /// read (a caller holding text builds the key once, at its door). ⚠ An engine's account mark is
    /// `Engine::account_mark`: its bar closes and ticks live in the board cell, not here.
    #[inline]
    pub fn mark_of(&self, key: InstrumentKey) -> Option<f64> {
        self.marks.get(&key).copied()
    }

    /// Every `instrument -> mark` pair of the slot in insertion order (an engine's: `Engine::account_marks`).
    pub fn marks_iter(&self) -> impl Iterator<Item = (&InstrumentKey, &f64)> {
        self.marks.iter()
    }

    /// Which concept currently owns an instrument's slot, and the core-clock ms it was written at (an engine's:
    /// `Engine::account_mark_provenance`). Exposed for tests and diagnostics; no fold formula reads it.
    pub fn mark_provenance(&self, key: InstrumentKey) -> Option<(MarkSource, i64)> {
        self.mark_meta.get(&key).copied()
    }

    /// Override the STREAMED venue-mark ownership window (see [`MarkSource`]). The live runtime
    /// calls this from `CoreConfig::mark_staleness_ms`; `0` makes streamed-mark ownership expire
    /// immediately, restoring pure last-write-wins for that source.
    pub fn set_mark_staleness_ms(&mut self, ms: i64) {
        self.mark_staleness_ms = ms;
    }

    /// Override the RECONCILE-mark ownership window (see [`MarkSource`]'s "PER-SOURCE WINDOWS").
    /// The live runtime calls this from `CoreConfig::reconcile_mark_staleness_ms`. A window longer
    /// than the reconcile interval (`config.reconcile_interval_ms`) lets a reconcile mark hold its
    /// slot between passes; `0` makes it expire immediately. It matters only where a reconcile mark
    /// is written (`Engine::apply_snapshot`, reached only by tests and the frozen
    /// `fixtures/r5/` replay, not by the live driver's `ReconcileReports`), and it gates no
    /// reconcile pass.
    pub fn set_reconcile_staleness_ms(&mut self, ms: i64) {
        self.reconcile_staleness_ms = ms;
    }
}
