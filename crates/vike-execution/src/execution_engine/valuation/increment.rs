//! **A fill's equity by INCREMENT inside a fill scope** (owner's «да» of 2026-12-16): `AppliedFill::equity_after`, the
//! `ctx.equity` a `Strategy::on_fill` handler sizes from, is the account's equity right after THAT fill, so each fill of a
//! batch is valued on its own (a value asked for later would read the whole batch). Valued in full it is a walk over
//! every open position per fill (callgrind on main: 6 470 instr a fill at 100 positions, a fifth of `folio-core 10 000
//! 100`). Inside a fill scope it is valued in full ONCE and then moved by each fill alone.
//!
//! **What a fill moves.** Equity is `Engine::mode_equity`'s expression over the account's money (the seed, the balance
//! with every commission and funding, the realized PnL, a coin ledger's coin at `Engine::coin_rate`) and ONE walked term, the
//! unrealized PnL summed over the positions. The money is read off the account after each fill exactly as the full
//! valuation reads it, and the caps after it (`Engine::cap_at_coin_seed`, `Engine::cap_sizing_equity`) are applied the
//! same way, so only the walked term is incremented. While no price moves, a fill changes it by its own position's term
//! alone (the account's fold writes one key): the base keeps every position's term, so the running compensated sum takes
//! `-before` and `+after` (`vike_math::summation::neumaier_add`, two steps, so each step's rounding is carried) and the
//! position's term is replaced. A foreign-quoted position's conversion rides in its contract value and every rate write
//! counts an account write, so it needs nothing of its own.
//!
//! **The scope is the core's promise that no price moves.** `Engine::open_fill_scope` and `Engine::close_fill_scope`
//! bracket a phase in which NO price is written into this engine's board: `vike_core` opens one around a history
//! moment's fills at the open of several series (its P1, before the closes are written), and folds them through the
//! scoped entries (`Engine::fold_book_scoped`, `Engine::fold_fill_scoped`). Whether a fill is scoped is a COMPILE-TIME
//! word of the fold (`Engine::fold_fill`'s `SCOPED`), never a flag a fill tests: every other fill (a one-series step,
//! a live venue's fill, a tick run) folds main's code and is valued by `Engine::equity_after_fill`, as before (a flag
//! test there measured +2 instructions a fill). The equity walk itself (`Engine::resolved_unrealized`) is main's,
//! untouched: every split of it measured +22 instructions on each strategy valuation (`Engine::sizing_equity`, a tick
//! row's every quote). Inside, the base is dropped and the fill valued in full again
//! whenever anything else may have moved what the walk reads:
//! - an account write other than the fill's own (`Account::valuation_writes` must stand one above the base: a commission
//!   correction, funding, a venue account state, a liquidation, a restore, a contract value or rate, a refused fill);
//! - a fill that carried a venue mark (the fold writes it into the board: positions on that instrument move);
//! - a price config with a freshness window (the walk then reads the clock, which a strategy's order moves): no scope
//!   opens at all.
//!
//! **Bits.** The full valuation inside a scope takes each position's term as the equity walk does (its fresh bar close
//! alone, else its fresh side quote, else the law, `Engine::resolve_position_unrealized`: the law's answer every time)
//! into the same compensated sum, in the same order, as the walk (`Engine::resolved_unrealized`): the same total, bit for
//! bit (a debug build asserts it), so the first fill of a scope answers what it answered before. An increment is a different order of
//! additions: both sums carry their roundings, so they agree unless the exact sum lies within a carry's rounding of a
//! rounding boundary (one position: always the same bits). A debug build values every increment in full beside it and
//! asserts they agree within `INCREMENT_ULPS` units of the terms' scale (`debug_check_increment`).

use vike_model::InstrumentKey;
use vike_model::events::FillEvent;

use crate::execution_engine::{Engine, ExecutionClient};

impl<C: ExecutionClient> Engine<C> {
    /// **Open a fill scope**: the caller holds every price of this engine's board where it stands until
    /// [`Self::close_fill_scope`], so the fills folded meanwhile are valued by increment (the module doc). A price
    /// config with a freshness window reads the clock, which a strategy's order moves inside a phase: no scope opens.
    pub fn open_fill_scope(&mut self) {
        self.equity_cold.scope = !self.price_config.reads_clock();
        self.equity_cold.valid = false;
    }

    /// **Close the fill scope** [`Self::open_fill_scope`] opened, before the next price is written: every fill after it is
    /// valued in full. Closing a closed scope does nothing.
    pub fn close_fill_scope(&mut self) {
        self.equity_cold.scope = false;
        self.equity_cold.valid = false;
    }

    /// Whether a base stands, so the next fill is incremented from it: the suites' proof that a scope engaged.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fill_equity_base_stands(&self) -> bool {
        self.equity_cold.valid
    }

    /// **A plain moment's strategy equity** ([`Self::sizing_equity`] at the engine's own seed and price config, the
    /// core's `seed_cash` and price config on the primary): valued at the moment's first ask and kept, so the moment's
    /// other strategies read the same bits without a walk. Valid while nothing folds and no price moves, which a plain
    /// moment's quiet steps keep; the core forgets it as each plain moment's steps begin.
    #[inline]
    pub fn moment_equity(&self) -> f64 {
        match self.equity_cold.moment.get() {
            Some(equity) => equity,
            None => self.value_moment_equity(),
        }
    }

    /// [`Self::moment_equity`]'s first ask of the moment, out of the strategy's line.
    #[inline(never)]
    fn value_moment_equity(&self) -> f64 {
        let equity = self.sizing_equity(self.equity_seed, &self.price_config);
        self.equity_cold.moment.set(Some(equity));
        equity
    }

    /// **The strategy equity of an account that holds no position** ([`Self::sizing_equity`] at the engine's own seed
    /// and price config, its walk's empty sum `0.0` taken as read): what a plain moment on such an account writes into
    /// each step, with no walk to pay for. Its gone PnL is `0.0` with no test: `Account::gone_pnl` values only a paid long
    /// the book still holds, so an empty book's is an empty sum, the same bits once `balance + 0.0` is summed (never
    /// `-0.0`). Tested here, the plain moment paid a jump to the cold call's merge (+1 instr/bar, F0 2026-12-23).
    #[inline]
    pub fn empty_book_equity(&self) -> f64 {
        debug_assert!(self.account.positions.is_empty(), "a book with positions is walked");
        let (seed, config) = (self.equity_seed, &self.price_config);
        let equity = self.mode_equity(seed, 0.0, config, false);
        self.cap_sizing_equity(self.cap_at_coin_seed(equity, seed, self.coin_rate(config)))
    }

    /// The moment's strategy equity if a strategy asked it ([`Self::moment_equity`]), `None` while none did.
    #[inline]
    pub fn moment_equity_asked(&self) -> Option<f64> {
        self.equity_cold.moment.get()
    }

    /// A plain moment's steps begin: the last moment's strategy equity no longer stands.
    #[inline]
    pub fn forget_moment_equity(&self) {
        self.equity_cold.moment.set(None);
    }

    /// **The strategy equity a moment's bar steps and close fills share, kept ONE per key** (`vike_core` values it,
    /// [`Self::sizing_equity`] at its seed slot of this engine and its price config, at the moment's first ask, and keeps
    /// it here, [`Self::shared_equity_keep`]): the kept figure while its key stands, `None` when nothing is kept under
    /// it. The key: `moment`, the core's number of the moment (`vike_core`'s `CoreHot::moment_equity_gen`, moved as each
    /// such moment's steps begin: its closing prices moved what the last one read with no write counted, so a figure of
    /// an earlier moment never answers and opening a moment writes no engine); the account's write count unmoved (every
    /// write that can move the valuation counts); and the clock unmoved or one the valuation does not read
    /// (`PriceBoardConfig::reads_clock`: a step's own order stamps the engine with its step's time and moves nothing a
    /// price config with no freshness window reads), the figure then kept under the new clock where `REKEY` (a caller
    /// that may pay that call: `vike_core`'s `broker_equity` asks `false` in its line, inlined into every hook, and `true`
    /// in its out-of-line half; the call in that line moved the code of every function it is inlined into, F0
    /// 2026-12-26 `folio-core 10000 100 --idle` +2.69 instructions a step in the start's status tells). `vike_core`
    /// lends the engine for it on such a moment's bar steps (`StepEquityShared`) and its `CoreThread::broker_equity`
    /// reads and keeps the same cell, so N hearers of one moment value the account once while nothing writes it. ⚠ A
    /// debug build there values it afresh at every reuse and asserts the bits: a write the count misses fails there.
    ///
    /// How often: once per ask of a strategy equity on a bar step of a moment that is not plain, and per `vike_core`
    /// moment-cache read (`broker_equity`).
    #[inline]
    pub fn shared_equity_kept<const REKEY: bool>(&self, moment: u64) -> Option<f64> {
        let (kept, writes, now, equity) = self.equity_cold.shared.get()?;
        if kept != moment || writes != self.account.valuation_writes() {
            return None;
        }
        if now != self.now_ms {
            return if REKEY { self.shared_equity_rekeyed(moment, writes, equity) } else { None };
        }
        Some(equity)
    }

    /// [`Self::shared_equity_kept`] at a clock the kept figure was not valued at: kept under it when the valuation
    /// reads no clock, else `None`.
    ///
    /// How often: once per moment-cache read after a step's order moved the engine's clock.
    #[inline(never)]
    fn shared_equity_rekeyed(&self, moment: u64, writes: u64, equity: f64) -> Option<f64> {
        if self.price_config.reads_clock() {
            return None;
        }
        self.equity_cold.shared.set(Some((moment, writes, self.now_ms, equity)));
        Some(equity)
    }

    /// Keep `equity`, valued now ([`Self::sizing_equity`] at the core's seed slot of this engine), as the moment
    /// `moment`'s [`Self::shared_equity_kept`] under the key that stands: `vike_core`'s bar steps (`StepEquityShared`)
    /// and moment cache (`broker_equity_shared`) keep what they valued or reused here.
    ///
    /// How often: once per shared strategy equity valued (an account write, a moment) and per moment-cache valuation.
    #[inline]
    pub fn shared_equity_keep(&self, moment: u64, equity: f64) {
        let key = (moment, self.account.valuation_writes(), self.now_ms, equity);
        self.equity_cold.shared.set(Some(key));
    }

    /// The fold wrote a price into the board (a fill's venue mark): the base no longer stands.
    #[inline]
    pub(in crate::execution_engine) fn drop_fill_equity_base(&mut self) {
        self.equity_cold.valid = false;
    }

    /// Position `i`'s term of the unrealized walk (`Engine::resolved_unrealized`'s, the law's answer): its fresh bar
    /// close alone or its fresh side quote where the walk reads one in line, else the whole law
    /// (`Engine::resolve_position_unrealized`).
    #[inline]
    fn unrealized_term(
        &self,
        slots: &[super::ValuationSlot],
        i: usize,
        key: InstrumentKey,
        entry: &crate::account::PositionEntry,
    ) -> f64 {
        let config = &self.price_config;
        let term = match self.bar_close_unrealized(slots, i, key, entry, config.bar_max_age_ms) {
            Some(u) => u,
            None => match self.quote_unrealized(slots, i, key, entry, config) {
                Some(u) => u,
                None => self.resolve_position_unrealized(slots, i, key, entry, config).0,
            },
        };
        debug_assert_eq!(
            term.to_bits(),
            self.resolve_position_unrealized(slots, i, key, entry, config).0.to_bits(),
            "position {i}'s term valued off the law"
        );
        term
    }

    /// **A SCOPED fill's `AppliedFill::equity_after`** (`Engine::fold_fill::<true>`), right after the fill folded and
    /// the valuation table caught up ([`Self::sync_valuation_slots`]): moved by the fill alone from the base while one
    /// stands, else valued in full by the walk's own terms, every position's term and their sum kept as the base (a sum
    /// that is not finite is none). [`Self::equity_after_fill`] itself when no scope is open (a scoped entry called
    /// outside one, or a scope a clock-reading price config never opened).
    #[inline(never)]
    pub(in crate::execution_engine) fn fill_equity_scoped(&mut self, fill: &FillEvent) -> f64 {
        if !self.equity_cold.scope {
            return self.equity_after_fill();
        }
        if self.equity_cold.valid
            && let Some(unrealized) = self.fill_unrealized_moved(fill)
        {
            self.equity_cold.writes = self.account.valuation_writes();
            return self.fill_equity_at(unrealized);
        }
        let slots = &self.valuation_slots;
        let mut terms = std::mem::take(&mut self.equity_cold.terms);
        terms.clear();
        let mut sum = vike_math::summation::CompensatedSum::default();
        // The equity walk's own tuned loop (`Engine::resolved_unrealized`): the table cut to the positions' length and
        // each position whose slot is its own and whose cell holds a fresh bar close alone valued in line, keeping its
        // term; the first that is not hands the rest to the whole law per position (`Self::unrealized_term`). The same
        // terms in the same order into the same sum: the same bits (a debug build asserts the total below).
        let positions = self.account.positions.as_slice();
        let bar_max_age_ms = self.price_config.bar_max_age_ms;
        let mut from = 0;
        if let Some(row) = slots.get(..positions.len()) {
            while let Some(((key, _side), entry)) = positions.get_index(from) {
                let Some(u) = self.bar_close_unrealized(row, from, *key, entry, bar_max_age_ms)
                else {
                    break;
                };
                terms.push(u);
                sum.add(u);
                from += 1;
            }
        }
        for (i, ((key, _side), entry)) in positions.iter().enumerate().skip(from) {
            let u = self.unrealized_term(slots, i, *key, entry);
            terms.push(u);
            sum.add(u);
        }
        let unrealized = sum.total();
        debug_assert_eq!(
            unrealized.to_bits(),
            self.resolved_unrealized(&self.price_config).to_bits(),
            "the fill scope's base walk added its terms off the equity walk"
        );
        self.equity_cold.terms = terms;
        self.equity_cold.sum = sum;
        self.equity_cold.valid = unrealized.is_finite();
        self.equity_cold.writes = self.account.valuation_writes();
        let equity = self.fill_equity_at(unrealized);
        debug_assert_eq!(
            equity.to_bits(),
            self.equity_after_fill().to_bits(),
            "the fill scope's full valuation answered off `equity_after_fill`"
        );
        equity
    }

    /// The base moved by this fill's position alone (the module doc), kept as the new base; `None` (the fill is then
    /// valued in full) when an account write beside the fill's own came between, the position is not one the base holds
    /// or this fill appended, or its term is not finite. The key is the one the account's fold writes
    /// (`Account::apply_fill`: its venue, the fill's symbol and position side).
    fn fill_unrealized_moved(&mut self, fill: &FillEvent) -> Option<f64> {
        if self.account.valuation_writes() != self.equity_cold.writes.wrapping_add(1) {
            return None;
        }
        let key =
            (InstrumentKey { venue: self.account.venue, symbol: fill.symbol }, fill.position_side);
        let (at, entry) = self.account.position_indexed(&key)?;
        let held = self.equity_cold.terms.len();
        // positions are only appended: one past the base's is the one this fill opened
        let old = match at.cmp(&held) {
            std::cmp::Ordering::Less => self.equity_cold.terms.get(at).copied(),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => return None,
        };
        let new = self.unrealized_term(&self.valuation_slots, at, key.0, entry);
        if !new.is_finite() {
            return None;
        }
        let mut sum = self.equity_cold.sum;
        if let Some(old) = old {
            sum.add(-old);
        }
        sum.add(new);
        let unrealized = sum.total();
        #[cfg(debug_assertions)]
        self.debug_check_increment(unrealized);
        match self.equity_cold.terms.get_mut(at) {
            Some(term) => *term = new,
            None => self.equity_cold.terms.push(new),
        }
        self.equity_cold.sum = sum;
        Some(unrealized)
    }

    /// The equity of a walked unrealized term: [`Self::equity_after_fill`]'s expression ([`Self::sizing_equity`] at the
    /// engine's own seed and price config) with `unrealized` for its walk.
    /// `inline(always)`: its frame inside the scoped fill's valuation, whose tail call to it a build's CGU split could
    /// lose (+8 instr/step); F0 folio-core 10 000 100 -82.76 instr/bar, 100 000 10 -8.30.
    ///
    /// An `Authoritative` account with a paid holding gone (`Account::paid_shortfall`) is valued out of line
    /// ([`Self::fill_equity_at_gone`]); every other one takes `Account::gone_pnl`'s `0.0` with no call (the walk's call
    /// merged into the caps cost a Delta book's plain moment 7 instr/bar, F0 2026-12-23).
    ///
    /// The `Authoritative` test is a `std::hint::cold_path`, as [`Self::mode_equity`]'s is: inlined here, that one is
    /// merged into this test and its hint lost, so the two arms weighed even and a change elsewhere in the codegen unit
    /// laid the cold arm's equity before the shared cap and return (the Delta arm then jumped to them: F0 `folio-core`
    /// +1 instr/fill, callgrind 2026-12-25).
    /// How often: once per scoped fill (twice in [`Self::fill_equity_scoped`]'s code, one per path, one taken a fill).
    #[inline(always)]
    fn fill_equity_at(&self, unrealized: f64) -> f64 {
        if self.account.balance_mode == crate::BalanceMode::Authoritative {
            std::hint::cold_path();
            if !self.account.paid_shortfall.is_empty() {
                return self.fill_equity_at_gone(unrealized);
            }
        }
        let (seed, config) = (self.equity_seed, &self.price_config);
        let equity = self.mode_equity(seed, unrealized, config, false);
        self.cap_sizing_equity(self.cap_at_coin_seed(equity, seed, self.coin_rate(config)))
    }

    /// [`Self::fill_equity_at`] of an `Authoritative` account with a shortfall open: the gone PnL walked at the
    /// resolver's prices, as [`Self::resolved_equity`] values it. Cold: a coin withdrawn or sold by hand, until its
    /// confirm.
    #[cold]
    #[inline(never)]
    fn fill_equity_at_gone(&self, unrealized: f64) -> f64 {
        let (seed, config) = (self.equity_seed, &self.price_config);
        let equity = self.mode_equity(seed, unrealized, config, true);
        self.cap_sizing_equity(self.cap_at_coin_seed(equity, seed, self.coin_rate(config)))
    }

    /// **The debug check**: the increment's unrealized term against the full walk's, within `INCREMENT_ULPS` units of
    /// the scale of the terms (Σ|term|). Both are compensated sums of the same terms: each lies within one rounding of
    /// its total (ε·|sum|) plus its carry's roundings (second order, n·ε²·Σ|term|), so they differ by at most about
    /// 2ε·Σ|term|; a stale base (a price moved inside the scope, a write not counted) misses by a whole term's move.
    #[cfg(debug_assertions)]
    fn debug_check_increment(&self, unrealized: f64) {
        let slots = &self.valuation_slots;
        let full = self.resolved_unrealized(&self.price_config);
        let scale: f64 = self
            .account
            .positions
            .iter()
            .enumerate()
            .map(|(i, ((key, _side), entry))| {
                self.resolve_position_unrealized(slots, i, *key, entry, &self.price_config).0.abs()
            })
            .sum();
        let tolerance = super::INCREMENT_ULPS * f64::EPSILON * scale;
        debug_assert!(
            (unrealized - full).abs() <= tolerance,
            "a fill's incremented unrealized PnL {unrealized} is off the full walk's {full} by more than {tolerance} \
             (scale {scale}): the base did not stand (a price written inside the fill scope, an account write not counted)"
        );
    }
}
