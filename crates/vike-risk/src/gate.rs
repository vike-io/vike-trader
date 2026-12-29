//! **The pre-trade gate's judgement**: `RiskGate`'s methods (the entry points `check`, `check_with_book`,
//! `check_modify`, `check_terms` and `check_combo`, and the one body `judge` they share). An impl-only child on purpose:
//! rustc compiles a method in its self type's module, so `struct RiskGate`, its free helpers and every free law it
//! calls stay at the crate root, and this file adds no codegen unit (a free item here would be its own, reshuffling
//! the release build's 16: `crates/vike-model/CLAUDE.md`'s "A hot file stays whole").

use std::collections::VecDeque;
use vike_marketdata::L2Book;
use vike_model::{
    OrderRequest, RefusalOrderDenial, RiskLimits, TradingStatus, TradingStatusCause, cap_on_step,
    round_to,
};

use super::impact::{scoped_impact_veto, take_scope};
use super::{
    GateLimits, GridTerms, OrderShape, RefusalExecutionRisk, RiskContext, RiskGate,
    RiskOpenPositions, RiskVerdict, band_refusal, judged_limit, keep_row_hint,
    reduce_only_round_down, sent_terms, still_executable, trading_status_admits,
};

impl RiskGate {
    pub fn new(limits: RiskLimits) -> Self {
        RiskGate {
            limits: GateLimits {
                limits,
                nothing_armed: None,
                grid_alone: None,
                bands_held: None,
                lot_held: None,
                open_positions_armed: None,
            },
            require_mark: false,
            order_times: VecDeque::new(),
            read_market_data: false,
            row_hints: Vec::new(),
        }
    }

    /// **One order's per-symbol limits, read by NUMBER** ([`RiskLimits::row_number`],
    /// [`RiskLimits::symbol_limits_at`]): `slot` is the caller's dense number for where the order was born (`vike_core`:
    /// its mount's own series id), under which this gate keeps the row number it found, so the next order born there
    /// reads that row and confirms it with one compare of its handle. No slot, or a number that no longer names the
    /// order's symbol, finds the row by that compare over the rows (no text read, nothing hashed) and keeps it. While
    /// the limits hold no per-symbol fact nothing is read or kept.
    ///
    /// `#[inline]`: a gate holding no per-symbol row asks one test here, in its caller's frame.
    #[inline]
    pub fn symbol_limits_of(
        &mut self,
        symbol: vike_marketdata::Symbol,
        slot: Option<usize>,
    ) -> vike_model::SymbolLimits {
        // no row held: no number to find or keep
        if self.limits.symbol_rows.is_empty() {
            return self.limits.symbol_limits_at(None);
        }
        self.symbol_limits_held(symbol, slot)
    }

    /// [`Self::symbol_limits_of`] while the limits hold a per-symbol row.
    #[inline(never)]
    fn symbol_limits_held(
        &mut self,
        symbol: vike_marketdata::Symbol,
        slot: Option<usize>,
    ) -> vike_model::SymbolLimits {
        let kept = slot.and_then(|s| self.row_hints.get(s)).filter(|&&n| n != u32::MAX);
        let hint = kept.map(|&n| n as usize);
        let n = self.limits.row_number(hint, symbol);
        if let (Some(s), Some(found)) = (slot, n)
            && hint != Some(found)
        {
            keep_row_hint(&mut self.row_hints, s, found);
        }
        self.limits.symbol_limits_at(n)
    }

    /// **Whether the last verdict read data the command journal does not hold** (package 2's C.1b): a mark, a price
    /// or a book, or a figure priced from one (equity, committed margin, exposure). A replay of the journal has the
    /// marks of its base `Snapshot` only, so such a verdict may come out otherwise there; the boot restore then
    /// records the order's reports as unverified instead of regenerating them (`vike_core`'s
    /// `CoreThread::journal_execution_report`). Set only where a lane that ran reads such data; the throttle, the
    /// trading state, the position, the grid and the quote rate are journaled and set nothing. Nothing on the live
    /// path reads it.
    pub fn last_verdict_read_market_data(&self) -> bool {
        self.read_market_data
    }

    /// **Whether this gate arms no lane that reads a price, a value or an exposure**: its limits arm nothing
    /// ([`RiskLimits::arms_nothing`]) and the mark floor is off. Such a gate's verdict reads, of its
    /// [`RiskContext`], only the trading state, the position, the quote leg's staleness and the clock (side, trading
    /// status, size, the quote-rate refusal and the unarmed throttle), so `Engine::gate_verdict` builds only those, and
    /// the gate judges it by those lanes alone ([`Self::judge`]'s `ARMS_NOTHING` copy).
    /// The limits' answer is counted once per write of them and kept ([`GateLimits`]): a per-order read is one byte,
    /// not ≈19 knobs. `&mut` for that keeping alone, as [`Self::symbol_limits_of`]'s hint. The same count keeps the
    /// open-position answer ([`GateLimits::open_positions_unarmed`]), which every order judged after it then reads as
    /// one byte too. The read is in line (two callers, the engine's context builder and [`Self::judged`]); the count
    /// is [`Self::arms_nothing_counted`]'s.
    ///
    /// How often: twice per judged order (the byte), the count once per write of the limits.
    #[inline]
    pub fn arms_nothing(&mut self) -> bool {
        if self.require_mark {
            return false;
        }
        match self.limits.nothing_armed {
            Some(nothing) => nothing,
            None => self.arms_nothing_counted(),
        }
    }

    /// [`Self::arms_nothing`]'s count of limits not counted since their last write: whether they arm nothing, and
    /// whether they state an open-position limit ([`GateLimits::open_positions_unarmed`]), both kept.
    ///
    /// How often: once per write of the limits (the first order judged after it).
    #[cold]
    #[inline(never)]
    fn arms_nothing_counted(&mut self) -> bool {
        let held = &mut self.limits;
        held.open_positions_armed = Some(held.limits.arms_open_positions());
        *held.nothing_armed.insert(held.limits.arms_nothing())
    }

    /// **Whether this gate arms no lane but the grid's rounding**: its limits arm the grid alone
    /// ([`RiskLimits::arms_grid_alone`]: a tick and a lot at most, no floor, ceiling, collar, margin, band or book knob)
    /// and the mark floor is off. Such a gate judges an order by the lanes [`Self::judge`]'s `ARMS_NOTHING` copy runs,
    /// on the order as the grid puts it out, and reads no market data ([`Self::modify_terms_on_grid`]). Counted once
    /// per write of the limits and kept ([`GateLimits`]), as [`Self::arms_nothing`] is.
    ///
    /// How often: once per modify a history core makes by its order's number, the count once per write of the limits.
    #[inline]
    pub fn arms_grid_alone(&mut self) -> bool {
        if self.require_mark {
            return false;
        }
        match self.limits.grid_alone {
            Some(alone) => alone,
            None => self.arms_grid_alone_counted(),
        }
    }

    /// [`Self::arms_grid_alone`]'s count of limits not counted since their last write, kept.
    ///
    /// How often: once per write of the limits (the first history modify judged after it).
    #[cold]
    #[inline(never)]
    fn arms_grid_alone_counted(&mut self) -> bool {
        let held = &mut self.limits;
        *held.grid_alone.insert(held.limits.arms_grid_alone())
    }

    /// **Whether these limits hold any symbol to a lot** ([`RiskLimits::holds_lot`]), the fill fold's per-fill question
    /// (the owner's ruling of 2026-12-22: a fill's position within dust of whole lots IS that many lots). Counted once
    /// per write of the limits and kept ([`GateLimits`]): limits holding none answer in one byte, in the caller's frame.
    #[inline]
    pub fn holds_lot(&mut self) -> bool {
        self.limits.lot_held != Some(false) && self.count_lot_held()
    }

    /// [`Self::holds_lot`] when the kept answer is not "none": counted (once per write) and kept.
    #[cold]
    #[inline(never)]
    fn count_lot_held(&mut self) -> bool {
        let held = &mut self.limits;
        *held.lot_held.get_or_insert_with(|| held.limits.holds_lot())
    }

    /// The trading status the gate judges by, built from the engine's bare state: no cause reaches the gate.
    /// It stands in `Operator`, whose refusal is the state's own word (`halted`, `reduce-only`), so the
    /// verdicts are the inline arms'. ⚠ Never the core's folded status (vike-core's status cache): its
    /// facts are not journaled, and a gate reading them would refuse live what a replay admits (the module
    /// doc's "The trading status").
    fn status_of(ctx: &RiskContext) -> TradingStatus {
        // `Operator` stands at any step but `Active`, so `None` is exactly the `Active` status.
        TradingStatus::new(None, ctx.trading_state, TradingStatusCause::Operator, 0)
            .unwrap_or(TradingStatus::active(None, 0))
    }

    fn deny(denial: RefusalOrderDenial) -> RiskVerdict {
        Self::deny_as(Self::refusal(denial))
    }

    /// A denial whose refusal carries more than its word (figures, the leg it names).
    fn deny_as(refusal: RefusalExecutionRisk) -> RiskVerdict {
        RiskVerdict::denied(refusal)
    }

    /// [`Self::deny`]'s refusal, as [`Self::judge`] answers it (the verdict is built by its caller): the lane's
    /// word alone, formatted by nobody here.
    fn refusal(denial: RefusalOrderDenial) -> RefusalExecutionRisk {
        RefusalExecutionRisk::Plain { denial }
    }

    /// The terms of an order whose price, trigger price or quantity is no finite number
    /// (`vike_model::non_finite_refusal`), boxed as [`RefusalExecutionRisk::Terms`] carries them, or `None`. Out of
    /// line and cold: the per-order path keeps [`Self::judge`]'s entry test alone, and no building of the boxed terms.
    /// Each site builds its refusal itself, so the lane it denies on is read off the site (vike-config's
    /// `ceilings_are_distinct`).
    #[cold]
    #[inline(never)]
    fn non_finite(request: &OrderRequest) -> Option<Box<vike_model::RefusalOrderTerms>> {
        let (price, trigger, qty) = (request.price, request.trigger_price, Some(request.qty));
        vike_model::non_finite_refusal(price, trigger, qty).map(Box::new)
    }

    /// [`Self::judge`]'s open-position lane on limits that may state one: `armed` learns whether they do
    /// ([`RiskLimits::arms_open_positions`], kept until their next write, [`GateLimits`]), and then the first of the
    /// three limits the order's symbol would go past (`open`, the OTHER symbols holding a slot, plus one) names the
    /// refusal, the account's count first, then the count of the order's side (`side`, `1` a buy and `-1` a sell). An
    /// absent limit is no limit. `Ok(true)` (and every refusal) says a limit is stated, which marks the verdict as one
    /// that read market data: a lane twin's partner counts are never journaled, so a replay takes the recorded verdict.
    /// The mark is RETURNED, not written through a `&mut bool`: a flag whose address reaches this out-of-line call is
    /// a stack slot in the caller, and the compiler then also stores its `false` on every order (F0 2026-12-29: +1
    /// instruction per judged order in `check_terms_plain`).
    ///
    /// How often: once per judged order that is no covered reduce on a gate stating an open-position limit, and the
    /// first such order after a write of limits stating none; every other order reads the kept byte in the gate's
    /// frame.
    #[cold]
    #[inline(never)]
    fn open_positions_refusal(
        limit: &RiskLimits,
        armed: &mut Option<bool>,
        (side, open): (i32, RiskOpenPositions),
    ) -> Result<bool, RefusalExecutionRisk> {
        if !*armed.get_or_insert_with(|| limit.arms_open_positions()) {
            return Ok(false);
        }
        let past = |max: Option<u16>, held: u16| max.is_some_and(|max| held >= max);
        if past(limit.open_positions_max, open.all) {
            return Err(Self::refusal(RefusalOrderDenial::OverOpenPositions));
        }
        if side == 1 && past(limit.open_long_max, open.long) {
            return Err(Self::refusal(RefusalOrderDenial::OverOpenLong));
        }
        if side == -1 && past(limit.open_short_max, open.short) {
            return Err(Self::refusal(RefusalOrderDenial::OverOpenShort));
        }
        Ok(true)
    }

    /// **Whether `figure`, already past `cap`, is past it by more than the float dust of its judgement** (decision
    /// 0346): `figure > cap_on_step(cap, scale, one lot's worth at price)`, the lot's worth `0.0` with no lot. The
    /// notional and exposure lanes of [`Self::judge`] ask it only once the plain `figure > cap` holds (the
    /// minimum-notional lane in the floor form, the venue's floor the `figure` and the order's notional the `cap`),
    /// which is the same verdict: [`cap_on_step`] adds a dust that is never negative (and none when it is not finite), so a
    /// figure past `cap_on_step(cap, ..)` is past `cap`, and a NaN figure or cap is past neither. So an order under
    /// its cap computes no lot's worth and no dust.
    ///
    /// `inline(always)`: a refusal is no rare event on an account that trades at its cap (the sampled bench's `denied`
    /// row refuses every fourth bar), and a call there spills every float the judgement holds (each is caller-saved);
    /// behind the plain `figure > cap`, an order under its cap runs none of it (F0 2026-12-28, `sampled-core 100000
    /// denied`: +11.84 instr/bar as a cold call, -0.68 in line).
    ///
    /// How often: once per judged order whose notional or exposure passes an armed cap, or whose notional is under an
    /// armed minimum notional (a refusal, or float dust at the cap or floor); never for an order inside them.
    #[inline(always)]
    fn past_cap_dust(
        figure: f64,
        cap: f64,
        scale: f64,
        lot: Option<f64>,
        value: vike_model::ContractValue,
        price: f64,
    ) -> bool {
        figure > cap_on_step(cap, scale, lot.map_or(0.0, |lot| value.order_notional(lot, price)))
    }

    /// [`Self::past_cap_dust`] of the symbol's projected exposure `projected` against `max_total_exposure`, the scale
    /// the larger of the position's gross notional at the mark and the projection (both summed into the judgement),
    /// a step one lot's worth at the mark.
    ///
    /// `inline(always)`: [`Self::past_cap_dust`]'s reason and F0 row, the same refusal path.
    ///
    /// How often: once per judged order whose projected exposure passes an armed `max_total_exposure`.
    #[inline(always)]
    fn exposure_past_cap_dust(
        projected: f64,
        cap: f64,
        position: f64,
        lot: Option<f64>,
        value: vike_model::ContractValue,
        mark: f64,
    ) -> bool {
        let scale = value.gross_notional(position, mark).max(projected);
        Self::past_cap_dust(projected, cap, scale, lot, value, mark)
    }

    /// **Whether an order margin `order_margin` the plain free buying power `free` does not fund fits its float
    /// dust** (decision 0346): `free` is a float sum, so a margin past it by no more than [`cap_on_step`] of it (the
    /// scale the largest of the equity, the margin used and the closing credit, a step one lot's margin) is funded.
    /// [`Self::judge`]'s margin lane asks it only once `vike_model::has_sufficient_margin(free, order_margin)` fails,
    /// which is the same verdict: the dust is never negative, so a margin within `free` is within its cap, and a NaN
    /// one is within neither.
    ///
    /// `inline(always)`: [`Self::past_cap_dust`]'s reason and F0 row, the same refusal path.
    ///
    /// How often: once per judged order whose margin the plain free buying power does not fund (a refusal, or float
    /// dust at the edge).
    #[inline(always)]
    fn margin_fits_dust(
        free: f64,
        order_margin: f64,
        ctx: &RiskContext,
        ref_price: f64,
        lot: Option<f64>,
        initial_margin_requirement: f64,
    ) -> bool {
        let lot_margin = ctx.contract_value.initial_margin(
            ref_price,
            lot.unwrap_or(0.0),
            1.0,
            initial_margin_requirement,
        );
        let scale = ctx.equity.abs().max(ctx.margin_used).max(ctx.closing_credit.abs());
        vike_model::has_sufficient_margin(cap_on_step(free, scale, lot_margin.abs()), order_margin)
    }

    /// A combo's leg on `symbol` refused by `refusal`.
    fn leg(symbol: vike_marketdata::Symbol, refusal: RefusalExecutionRisk) -> RefusalExecutionRisk {
        RefusalExecutionRisk::Leg { symbol, refusal: Box::new(refusal) }
    }

    /// Book-free gate — exactly [`RiskGate::check_with_book`] with no book, so the impact
    /// knobs are inert.
    pub fn check(&mut self, request: &OrderRequest, ctx: &RiskContext) -> RiskVerdict {
        self.check_with_book(request, ctx, None)
    }

    /// The gate with an optional live L2 book for the order's `(venue, symbol)` — the entry
    /// point a caller that already holds both should use (see the module doc). When the book is
    /// `None`, or both impact knobs are off, NO book work happens and the verdict is identical
    /// to [`RiskGate::check`].
    pub fn check_with_book(
        &mut self,
        request: &OrderRequest,
        ctx: &RiskContext,
        book: Option<&L2Book>,
    ) -> RiskVerdict {
        self.check_inner(request, ctx, book, true, 0.0)
    }

    /// The gate for an ORDER MODIFICATION — every risk lane [`RiskGate::check`] runs, over the
    /// PROJECTED order (the resting request with the modify's new qty/price folded in), but WITHOUT
    /// consuming a rate-limit slot: the resting order consumed one at submit, and charging every
    /// modify would throttle a modify-heavy maker (`vike_market_making`'s `SpreadMaker`) out of quoting. Every
    /// other lane still judges it, because a modify changes the SIZE of live exposure.
    ///
    /// **`already_executed` is how much of `request.qty` has ALREADY executed** (so is inside
    /// `ctx.position_size`); [`still_executable`] is the full statement. `0.0` on every path that
    /// is not a modify of a partially filled order. **The caller owns the venue fact**
    /// (`vike_model`'s `modify_semantics`). Book-free like [`RiskGate::check`].
    pub fn check_modify(
        &mut self,
        request: &OrderRequest,
        ctx: &RiskContext,
        already_executed: f64,
    ) -> RiskVerdict {
        self.check_inner(request, ctx, None, false, already_executed)
    }

    /// **A modify's terms on a gate that arms the grid alone** ([`Self::arms_grid_alone`]), judged with no
    /// [`RiskContext`] and no copy of the order: the price, trigger and size [`Self::check_modify`] admits the order
    /// at as MODIFIED (`request`, the resting order, with `projected`: its size, price and trigger as the modify would
    /// leave them), or `None` wherever that gate might refuse it or read more than `request` and `projected`. Its
    /// caller then judges the modify by [`Self::check_modify`], so `None` changes nothing.
    ///
    /// Such a gate refuses an order only by the lanes up to the stale conversion rate ([`Self::judge`]'s doc, its
    /// `ARMS_NOTHING` copy): every lane after them is armed by a knob its limits leave off, the throttle takes no slot
    /// for a modify, and none reads market data. Of those lanes: a number that is no number, a side that is not ±1 and
    /// a size the grid leaves at zero or below are answered `None`, as are a trading state that is not `Active` (the
    /// only status that reads no position) and a stale rate (whose covered-reduce exemption reads one). What is left
    /// admits the order, at [`sent_terms`] on the order's grid (the lot only where it is above zero, as `judge` reads
    /// it), or as projected on a gate that arms nothing ([`Self::arms_nothing`]: no tick and no lot, on which that law
    /// moves nothing). A debug build judges the projected order by [`Self::check_modify`] as well and holds the two
    /// equal.
    ///
    /// How often: once per modify a history core makes by its order's number; never live.
    pub fn modify_terms_on_grid(
        &mut self,
        request: &OrderRequest,
        (qty, price, trigger_price): (f64, Option<f64>, Option<f64>),
        (trading_state, quote_stale): (vike_model::TradingState, bool),
    ) -> Option<GridTerms> {
        let side = request.side;
        if !self.arms_grid_alone()
            || trading_state != vike_model::TradingState::Active
            || quote_stale
            || (side != 1 && side != -1)
            || vike_model::not_finite(Some(qty))
            || vike_model::not_finite(price)
            || vike_model::not_finite(trigger_price)
        {
            return None;
        }
        // limits that arm nothing hold no tick and no lot, on which `sent_terms` moves nothing: no grid is read
        let (sent_price, sent_trigger, sent_qty) = if self.arms_nothing() {
            (price, trigger_price, qty)
        } else {
            let grid = self.limits.grid_for(request.symbol);
            let lot = grid.lot_size.filter(|&lot| lot > 0.0);
            let asked = (price, trigger_price);
            sent_terms(&request.order_type, side, asked, qty, (grid.tick_size, lot))
        };
        // the size lane's `qty <= 0.0`; a size that is no number goes to the full lanes
        if sent_qty.is_nan() || sent_qty <= 0.0 {
            return None;
        }
        let terms = GridTerms { price: sent_price, qty: sent_qty, trigger_price: sent_trigger };
        #[cfg(debug_assertions)]
        {
            // the full lanes, on the order as modified and the two facts that reach them: no lane such a gate arms
            // reads another
            let mut projected = request.clone();
            (projected.qty, projected.price, projected.trigger_price) = (qty, price, trigger_price);
            let ctx = RiskContext { trading_state, quote_stale, ..RiskContext::default() };
            let full = self.check_modify(&projected, &ctx, 0.0).request.map(|r| GridTerms {
                price: r.price,
                qty: r.qty,
                trigger_price: r.trigger_price,
            });
            let bits = |t: GridTerms| {
                (t.price.map(f64::to_bits), t.qty.to_bits(), t.trigger_price.map(f64::to_bits))
            };
            assert!(
                full.map(bits) == Some(bits(terms)) && !self.read_market_data,
                "the grid's modify terms {terms:?} where every lane answers {full:?}"
            );
        }
        self.read_market_data = false;
        Some(terms)
    }

    /// The one gate body. `consume_throttle` is the ONLY behavioral parameter: `true` is the
    /// single-order path, `false` runs every check EXCEPT the sliding-window throttle — a modify,
    /// and a combo's synthetic per-leg crossings (N legs are ONE venue order, so
    /// [`RiskGate::check_combo`] takes ONE slot after all legs pass). `already_executed` nets the
    /// modify double count out of the POSITION-PROJECTING lanes only ([`still_executable`]).
    fn check_inner(
        &mut self,
        request: &OrderRequest,
        ctx: &RiskContext,
        book: Option<&L2Book>,
        consume_throttle: bool,
        already_executed: f64,
    ) -> RiskVerdict {
        let rows = self.limits.symbol_limits(request.symbol);
        match self.judged::<false, false>(
            request,
            &rows,
            ctx,
            book,
            (consume_throttle, already_executed),
        ) {
            Ok(terms) => {
                let mut req = request.clone();
                terms.apply_to(&mut req);
                RiskVerdict { ok: true, request: Some(req), refusal: None }
            }
            Err(refusal) => Self::deny_as(refusal),
        }
    }

    /// [`RiskGate::check`] of an order its caller owns, judged where it lies: an admitted order's grid terms come back to
    /// be written into it ([`GridTerms::apply_to`]), so the order is never copied, and a refusal is its typed value, put
    /// into words by nobody here. The same lanes as [`RiskGate::check`], in the same order (one body, [`Self::judge`]).
    /// `rows`: the order's per-symbol limits as its caller read them by number ([`Self::symbol_limits_of`]), so the gate
    /// reads no map.
    pub fn check_terms(
        &mut self,
        request: &OrderRequest,
        rows: &vike_model::SymbolLimits,
        ctx: &RiskContext,
    ) -> Result<GridTerms, RefusalExecutionRisk> {
        self.judged::<false, false>(request, rows, ctx, None, (true, 0.0))
    }

    /// [`Self::check_terms`] of an order HELD PLAIN (`vike_model::OrderRequestPlain`: a market or a limit at a finite
    /// price, no trigger, attribute or combo leg; no other request can be handed here): the same lanes in the same
    /// order by the same body ([`Self::judge`]'s `PLAIN` copy), which asks none of what only another kind carries, so
    /// the same answer, for an order that is not reduce-only: this copy reads no reduce-only flag and holds no
    /// reduce-only lane ([`Self::check_terms_plain_reduce_only`] is a reduce-only one's). A debug build judges the
    /// order by the full lanes as well (short of the throttle's slot) and holds the two equal. How often: once per
    /// plain order that is not reduce-only.
    pub fn check_terms_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        rows: &vike_model::SymbolLimits,
        ctx: &RiskContext,
    ) -> Result<GridTerms, RefusalExecutionRisk> {
        self.check_terms_plain_as::<false>(request, rows, ctx)
    }

    /// [`Self::check_terms_plain`] of a plain order that IS reduce-only (the core's plain market close): the copy that
    /// judges the flag in the trading status and holds the reduce-only overshoot lane as the full lanes do. Its own
    /// entry, as the not-reduce-only one is, so both copies are compiled here and a caller holds no generic copy of
    /// the gate. How often: once per plain reduce-only order.
    pub fn check_terms_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        rows: &vike_model::SymbolLimits,
        ctx: &RiskContext,
    ) -> Result<GridTerms, RefusalExecutionRisk> {
        self.check_terms_plain_as::<true>(request, rows, ctx)
    }

    /// The body of [`Self::check_terms_plain`] (`REDUCE_ONLY` false) and [`Self::check_terms_plain_reduce_only`]
    /// (true): `REDUCE_ONLY` is the order's reduce-only flag, its caller's word (a debug build asserts it is the
    /// request's). How often: once per plain order; one caller a copy, so it lands in line.
    #[inline]
    fn check_terms_plain_as<const REDUCE_ONLY: bool>(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        rows: &vike_model::SymbolLimits,
        ctx: &RiskContext,
    ) -> Result<GridTerms, RefusalExecutionRisk> {
        let request = request.into_inner();
        debug_assert!(
            request.is_plain() && request.reduce_only == REDUCE_ONLY,
            "the plain gate took an order that is not plain, or told the wrong reduce-only flag"
        );
        #[cfg(debug_assertions)]
        let full = (
            self.judged::<false, false>(request, rows, ctx, None, (false, 0.0)),
            self.read_market_data,
        );
        let plain = self.judged::<true, REDUCE_ONLY>(request, rows, ctx, None, (true, 0.0));
        #[cfg(debug_assertions)]
        assert!(
            // the throttle's refusal is the one the full lanes were not asked: nothing past it is held equal
            plain == Err(Self::refusal(RefusalOrderDenial::RateLimited))
                // by their words: a refusal carrying a size that is no number is not equal to itself
                || (full.1 == self.read_market_data
                    && format!("{:?}", full.0) == format!("{plain:?}")),
            "the plain gate answers {plain:?} where the full one answers {full:?}"
        );
        plain
    }

    /// [`Self::judge`] with [`Self::last_verdict_read_market_data`] kept: what every entry point calls. A gate that
    /// arms nothing ([`Self::arms_nothing`]) is judged by `judge`'s `ARMS_NOTHING` copy, which runs only the lanes such
    /// a gate can refuse by; a debug build judges the order by every lane as well and holds the two equal.
    /// `PLAIN` and `REDUCE_ONLY` pass through to both copies as `judge` reads them.
    /// How often: once per order judged (a combo: once per leg).
    fn judged<const PLAIN: bool, const REDUCE_ONLY: bool>(
        &mut self,
        request: &OrderRequest,
        rows: &vike_model::SymbolLimits,
        ctx: &RiskContext,
        book: Option<&L2Book>,
        lanes: (bool, f64),
    ) -> Result<GridTerms, RefusalExecutionRisk> {
        let mut market = false;
        let verdict = if self.arms_nothing() {
            let unarmed = self.judge::<PLAIN, REDUCE_ONLY, true>(
                request,
                rows,
                ctx,
                book,
                lanes,
                &mut market,
            );
            #[cfg(debug_assertions)]
            {
                // an unarmed throttle takes no slot, so the full lanes may run with the same `lanes`
                let mut read = false;
                let full = self
                    .judge::<PLAIN, REDUCE_ONLY, false>(request, rows, ctx, book, lanes, &mut read);
                assert!(
                    // by their words: a refusal carrying a size that is no number is not equal to itself
                    read == market && format!("{full:?}") == format!("{unarmed:?}"),
                    "the unarmed gate answers {unarmed:?} where every lane answers {full:?}"
                );
            }
            unarmed
        } else {
            self.judge::<PLAIN, REDUCE_ONLY, false>(request, rows, ctx, book, lanes, &mut market)
        };
        self.read_market_data = market;
        verdict
    }

    /// [`Self::check_inner`]'s lanes; `market` is set by each lane that runs and reads data a journal does not hold
    /// ([`Self::last_verdict_read_market_data`]). An admitted order's answer is its grid terms (the price, size and
    /// trigger as they go out); every lane after the rounding reads those, the rest of the order as it came.
    /// `rows`: the order's per-symbol grid, collar and margin rate, read once ([`Self::check_terms`]').
    /// `PLAIN` ([`Self::check_terms_plain`]): the order is a plain one, so this copy holds no test of a trigger, a
    /// discretion or a combo leg, nor of a reduce-only flag unless `REDUCE_ONLY` (the plain order's flag, its caller's
    /// word; `false` with `PLAIN` off, where the flag is read as ever); every other lane is the one line both copies
    /// compile.
    ///
    /// `ARMS_NOTHING` ([`Self::judged`]): the gate arms no lane ([`Self::arms_nothing`]), so its limits hold no tick, no
    /// lot, no floor, no band, no collar, no margin rate, no ceiling, no book knob and no throttle, and no mark is
    /// required. Such a gate refuses only by the lanes up to the stale conversion rate, which this copy runs and then
    /// admits: a number that is no number, the side, the trading status (which reads the position under `Reducing`
    /// and `Halted` alone), a size that is not positive, and the stale rate (whose covered-reduce exemption reads the
    /// position). Every order goes out as stated (no grid moves it), the status is judged once (with no lot the size
    /// the grid rounded is the size asked), and no lane reads market data.
    fn judge<const PLAIN: bool, const REDUCE_ONLY: bool, const ARMS_NOTHING: bool>(
        &mut self,
        request: &OrderRequest,
        rows: &vike_model::SymbolLimits,
        ctx: &RiskContext,
        book: Option<&L2Book>,
        (consume_throttle, already_executed): (bool, f64),
        market: &mut bool,
    ) -> Result<GridTerms, RefusalExecutionRisk> {
        let limit = &self.limits.limits;
        let symbol_limits = rows;
        // The only quantity the position-projecting lanes below may use ([`still_executable`]).
        let executable = |qty: f64| still_executable(qty, already_executed);

        // A price, trigger price or quantity that is no finite number, refused first, cap or no cap: it would slip
        // every comparison below (`NaN > cap` is false) and a snap would make a NaN of an infinity.
        // `vike_model::non_finite_refusal` decides (`Self::non_finite`), asked only once its test of each number says so.
        // A plain order's price is a finite number or none and it has no trigger: its size alone is asked.
        if (vike_model::not_finite(Some(request.qty))
            || (!PLAIN
                && (vike_model::not_finite(request.price)
                    || vike_model::not_finite(request.trigger_price))))
            && let Some(terms) = Self::non_finite(request)
        {
            return Err(RefusalExecutionRisk::Terms { terms });
        }

        // side validation — must be exactly +1 or -1
        if request.side != 1 && request.side != -1 {
            return Err(Self::refusal(RefusalOrderDenial::InvalidSide));
        }

        // trading state (kill switch) — before anything else.
        //
        // ⚠ `Halted` STOPS OPENING RISK; IT MUST NEVER TRAP YOU IN A POSITION
        // (`docs/ops/kill-switches.md`'s law, which is also why cancels are gated by nothing). It
        // admits only `is_covered_reduce` — NOT `request.reduce_only` and NOT `Reducing`'s rule,
        // deliberately the STRICTEST of the three: the flag is caller-asserted, and trusting it
        // would admit a FLAT-book `reduce_only` order and a REVERSAL that overshoots and flips
        // through flat (long 2, `reduce_only` SELL 5 ⇒ short 3), both opening risk under a halt.
        // `is_covered_reduce` requires DIRECTION and COVERAGE (`|position| >= |qty|`), so it can
        // only shrink `abs(position)`, and it admits a genuine exit whether or not the flag is set.
        //
        // The states are a strict ladder — `Halted` ⊂ `Reducing` ⊂ `Active` — pinned by
        // [`halted_admits_strictly_less_than_reducing_which_admits_less_than_active`]. `Reducing`
        // trusts the flag on purpose: it is the state you trade out of. Both rules are
        // [`trading_status_admits`]'. An admitted reduce faces the REST of this ladder exactly as
        // under `Reducing`. The qty judged is the STILL-EXECUTABLE one, so re-pricing a half-done
        // exit still reads covered.
        //
        // A REDUCE is judged AS ITS LOT READS IT ([`vike_model::position_on_lot`] on [`vike_model::reduce_lot`], the
        // one reading every reader beside this gate takes too, as `vike_model::reduce_on_lot`), the position and the
        // size asked alike: a fill's float dust is no part of either, so a full close the core sized from the book
        // (`0.3 - 0.1` or `0.1 + 0.2` on a 0.1 lot, which go out as 0.2 and 0.3) is covered, no overshoot and, halted,
        // no trap. Every reduce test below reads `position` against what of the order is still to execute, read on the
        // lot as well: the two early arms on the size asked, the later ones on the size the grid rounded. A modify
        // whose venue takes the TOTAL size carries the dust there too (lot 0.01, 0.39 with 0.1 filled leaves
        // `0.29000000000000004`, the book's own). An order that does not oppose the position compares no size to it,
        // so it pays no snap.
        //
        // normalize: price onto the tick, size rounded to the lot — on the ORDER SYMBOL's grid. `limit`'s
        // scalars are ONE symbol's, so on an engine with `extra_symbols` they are the WRONG grid
        // for another (`round_to(0.5, Some(1.0)) == 0.0`, then denied as `non-positive-size`).
        // `grid_for` returns the scalars verbatim when no override exists. A limit's price goes on it
        // in the trader's favour, a buy down and a sell up (`vike_model::snap_limit`; the owner's «yes»
        // of 2026-12-21 to F1), never to the nearest tick, which could pay a buyer more than he
        // stated; a trigger by the order's side. [`sent_terms`], the law the tradehub door judges by.
        // Ahead of the early arms (it refuses nothing), so the rounding's one test of the lot is the lot reading's too: a
        // symbol with no lot reads nothing on one, and its order is judged as it came at no cost.
        // read in place: a copy put the whole grid on the stack for every order
        let grid = &symbol_limits.grid;
        // a plain order's flag only where its caller said it is reduce-only (`REDUCE_ONLY`)
        let (side, reduce_only) = (request.side, (!PLAIN || REDUCE_ONLY) && request.reduce_only);
        let asked = executable(request.qty);
        let sent = |lot| {
            if ARMS_NOTHING {
                // no tick and no lot: [`sent_terms`] on neither leaves every price and the size as stated
                let trigger = if PLAIN { None } else { request.trigger_price };
                return (request.price, trigger, request.qty);
            }
            if PLAIN {
                // a market's no price or a limit's own, and no trigger: [`sent_terms`] with no kind asked
                let (price, qty) =
                    vike_model::sent_on_grid(side, request.price, request.qty, grid.tick_size, lot);
                return (price, None, qty);
            }
            let terms = (request.price, request.trigger_price);
            sent_terms(&request.order_type, side, terms, request.qty, (grid.tick_size, lot))
        };
        let ((price, trigger_price, mut qty), position, asked, mut execution_quantity) =
            match grid.lot_size {
                Some(lot) if !ARMS_NOTHING && lot > 0.0 => {
                    let on = vike_model::reduce_lot(grid.lot_size, side, ctx.position_size);
                    let on_lot = |size| vike_model::position_on_lot(size, on);
                    let terms = sent(Some(lot));
                    (terms, on_lot(ctx.position_size), on_lot(asked), on_lot(executable(terms.2)))
                }
                _ => (sent(None), ctx.position_size, asked, asked),
            };
        let status = Self::status_of(ctx);
        let order = OrderShape::Order { side, qty: asked, reduce_only };
        if let Err(denial) = trading_status_admits(&status, order, Some(position)) {
            return Err(Self::refusal(denial));
        }

        // an unarmed gate's flag is off
        if (!PLAIN || REDUCE_ONLY)
            && !ARMS_NOTHING
            && limit.block_reduce_only_overshoot
            && request.reduce_only
        {
            // reduce-only overshoot (perp) — on the still-executable size, for the same reason as the
            // halt arm: the executed part of a half-done exit is already OUT of the position.
            if position.abs() < asked.abs() {
                return Err(Self::refusal(RefusalOrderDenial::ReduceOnlyOvershoot));
            }
            // A REDUCE-ONLY SIZE THE LOT ROUNDED PAST THE POSITION goes DOWN to the largest lot multiple the position
            // holds: with a 5.0 lot a reduce-only 18 against a position of 18 goes out as 15, never as 20, which on a
            // venue with no native reduce-only (an IBKR stock, dukascopy) opens 2. It never flips the side; what stays,
            // the part under one lot (the 3), is no order's on this grid. A position holding no whole lot is refused,
            // naming what stays. A submit and a modify both come through here (a modify keeps its executed part); the
            // arm above refuses an overshoot as stated, the caller's, before any side-effecting lane. With no lot the
            // size is as asked, which that arm judged.
            if position.abs() < execution_quantity {
                let stands = ctx.position_size;
                (qty, execution_quantity) = reduce_only_round_down(
                    grid.lot_size,
                    side,
                    (stands, position),
                    qty,
                    already_executed,
                )?;
            }
        }

        // validity
        if qty <= 0.0 {
            return Err(Self::refusal(RefusalOrderDenial::NonPositiveSize));
        }

        // THE BAND: a symbol whose venue's price grid moves with the price (an IBKR market rule, the datahub's row)
        // holds every price of the order to the band it falls in, a reduce too (the venue refuses it either way). Limits
        // that hold no banded grid test their kept byte ([`GateLimits`]) and read nothing more; unarmed ones hold none.
        if !ARMS_NOTHING
            && self.limits.bands_held != Some(false)
            && let Some((price, tick)) =
                band_refusal(limit, &mut self.limits.bands_held, request, price, trigger_price)
        {
            return Err(RefusalExecutionRisk::BrokenTerms { price, tick });
        }

        // ONE reduce predicate gates EVERY bypass in this ladder — the floors, the collar, the
        // account ceiling, buying power and the impact veto all read `covered_reduce`. A bare
        // `reduce_only` FLAG is not trusted: on a flat book there is nothing for the venue to
        // reduce, so nothing server-side catches a mis-tagged opening order, and
        // `OrderBrokerSimulator::apply_fill` (the reference) derives closing-ness from the ACTUAL position.
        //
        // ⚠ IT IS THE STILL-EXECUTABLE SIZE THAT IS JUDGED, not the wire qty
        // ([`still_executable`]): a modify's executed lots already left the position. On every
        // non-modify path `execution_quantity` IS the rounded `qty`. It is read on the lot as `position` is.
        let covered_reduce = vike_model::is_covered_reduce(side, position, execution_quantity);

        // THE HALT RE-CHECK, ON THE NORMALIZED SIZE. Lot rounding is half-to-EVEN and can round a
        // qty UP: with a 1.0 lot, a 1.6 order against a 1.8 position is covered raw but becomes
        // 2.0 on the wire and FLIPS the position short 0.2. The reason string stays `"halted"`
        // so an operator is told the halt refused them.
        //
        // ⚠ THIS ONE IS THE AUTHORITY; the arm at the top of this fn is DELIBERATE REDUNDANCY (a
        // mutation test proved you cannot tell them apart from behaviour). The early arm gives the
        // common opening-order-under-halt the reason `"halted"` rather than whichever lane fires
        // first, and keeps the refusal ahead of every side-effecting lane (no throttle slot). If
        // you are simplifying, DELETE THE EARLY ARM, never this one — dropping this one reopens the
        // flip that `halted_refuses_a_reduce_whose_lot_rounding_would_flip_the_position` catches.
        // Under `Reducing` it passes again: the side and the flag did not move. An unarmed gate holds no lot, so its
        // size is the one the early arm judged.
        let order = OrderShape::Order { side, qty: execution_quantity, reduce_only };
        if !ARMS_NOTHING && let Err(denial) = trading_status_admits(&status, order, Some(position))
        {
            return Err(Self::refusal(denial));
        }

        // ---- the CONVERSION RATE of a foreign-quoted symbol has gone stale (RUST-NATIVE) ----
        // Every number below for such a symbol — notional, exposure, margin — is the venue's unit
        // times a rate that has not been renewed for longer than the staleness window, i.e. a number
        // the market has left. An OPENING order is denied (fail closed, never par); a COVERED reduce
        // is never held up ("a stale rate must never trap a position"), the same predicate that
        // exempts the floors, the collar and the ceilings. Before the throttle, like every veto: a
        // denied order consumes no rate slot. A symbol quoted in the account's own currency is never
        // stale (`ctx.quote_stale` is `false`), so this is one bool test per order.
        if ctx.quote_stale && !covered_reduce {
            return Err(Self::refusal(RefusalOrderDenial::QuoteRateStale));
        }

        // An unarmed gate: no lane below can refuse (each is armed by a knob such limits leave off, the mark floor by
        // `require_mark`, which [`Self::arms_nothing`] reads too, and the throttle admits without a slot), and none
        // reads market data.
        if ARMS_NOTHING {
            return Ok(GridTerms { price, qty, trigger_price });
        }

        // ---- the MARK FLOOR (OPT-IN per gate, `Self::require_mark`; RUST-NATIVE) ----
        // The engine holds NO mark at all for its OWN symbol (never priced since boot: not a freshness
        // test, see `Self::require_mark`) and says so with a NaN `mark_price`
        // (`Engine::risk_context`, the only producer that answers it, and only for the mounted
        // symbol of an engine whose gate is armed): a market order would be judged at notional zero
        // and a limit order against itself, so every price-based cap below passes at any size. An
        // OPENING order is denied (fail closed) by a name that says why; a COVERED reduce is never
        // held up, the same predicate that exempts the collar and the ceilings. Before the collar and
        // the throttle, like every veto: the real cause, and no rate slot consumed. Unarmed it is
        // one bool test per order.
        if self.require_mark && !covered_reduce {
            *market = true; // whether the engine holds a mark
            if ctx.mark_price.is_nan() {
                return Err(Self::refusal(RefusalOrderDenial::NoMarkForMountedSymbol));
            }
        }

        // ⚠ A MARKET order fills at the market whatever price it names, so that number prices nothing:
        // 10 BTC "at 1" is judged exactly as 10 BTC with no price, at the mark, or refused below for
        // want of one. A TRIGGER on one still sizes it: `fixtures/r5/risk.json` pins that (case 133).
        // A DISCRETIONARY limit (decision 0267) is judged at its worst price, L + d for a buy and L − d
        // for a sell, by the collar, the notional and the margin alike: one `Option` test per order.
        // A plain order has no discretion, and its price is a limit's own or a market's none: its limit as it is.
        let limit_price = if PLAIN {
            price
        } else {
            let discretion = request.attributes.and_then(|a| a.discretionary_amount);
            judged_limit(&request.order_type, request.side, price, discretion)
        };

        // ---- fat-finger PRICE COLLAR (OPT-IN, RUST-NATIVE; see the module doc) ----
        // HERE, right after `covered_reduce` and BEFORE every price-derived axis: a mis-scaled
        // price also distorts notional/exposure/margin, so the operator would otherwise read
        // `over-max-notional` (or nothing) instead of the real cause. Before the throttle, like
        // every veto: a denied order must never consume a rate slot. Unarmed it is one `None` test.
        // The covered-reduce, combo and unpriced-mark skips are the module doc's.
        if let Some(collar) = symbol_limits.collar {
            let mark = ctx.mark_price;
            // a plain order is no combo
            let lone = PLAIN || request.combo_legs.is_empty();
            if !covered_reduce && lone {
                *market = true; // the band is the mark's, and a missing mark skips it
            }
            if !covered_reduce && lone && mark.is_finite() && mark > 0.0 {
                let band = collar.band(mark);
                // The TRIGGER as it goes out: a stop kind's is on the grid already (above), any
                // other kind's (a trailing activation, whose side is the venue's) is rounded to the
                // nearest tick for the comparison only; the limit `price` went on the tick by side above.
                let trig = trigger_price.map(|p| round_to(p, grid.tick_size));
                // Symmetric: 10× above and 10× below the mark are the same fat finger. A
                // non-finite price never gets here (the first lane refuses it); the guard stays, as
                // `NaN > band` is false. A market order has no price of its own and is skipped:
                // it is judged at the mark, whatever number it names, and no band refuses the mark.
                let outside = |p: f64| !p.is_finite() || (p - mark).abs() > band;
                if limit_price.is_some_and(outside) || trig.is_some_and(outside) {
                    return Err(Self::refusal(RefusalOrderDenial::PriceCollar));
                }
            }
        }

        // The below-min floors gate OPENING/increasing orders ONLY: a covered reduce/close is
        // exempt, the standing rule of `OrderBrokerSimulator::apply_fill` ("a closing fill must ALWAYS execute
        // so a position is never stranded below-min"). A dust flatten under the venue floor must
        // reach the venue, which may still reject it — the venue's call, not a local strand.
        //
        // A below-min REVERSAL (|qty| > |position|, flipping through flat) is NOT a covered reduce
        // — it opens the far side — so the gate denies it WHOLE, while `OrderBrokerSimulator::fill_terms`
        // splits it: the closing half fills, the opening half is refused. Neither opens the far
        // side. The capped flatten (qty ≤ |position|) is admitted, so nothing is stranded.
        if let Some(min_qty) = grid.min_qty
            && !covered_reduce
            && qty.abs() < min_qty
        {
            return Err(Self::refusal(RefusalOrderDenial::BelowMinQty));
        }
        // stop orders carry price=None + trigger_price; use trigger before mark
        let own_price = limit_price.or(trigger_price);
        let ref_price = own_price.unwrap_or(ctx.mark_price);
        // A priceless order on a symbol `AdmitSymbol` installed (decision 0173) whose reference price
        // has not arrived: its notional below would be ZERO and every price-based cap would pass it.
        // Only an `on_demand` row asks (a declared leg and the mounted symbol are judged as before),
        // a covered reduce is never stranded by it, and the row is the one the grid above was read from (whether
        // it asks decides whether the verdict read the mark).
        // ...and so is an order with a price of its own on such a symbol while the ENGINE holds no mark
        // for it: the collar and the exposure caps would have nothing to judge it against.
        if !covered_reduce && symbol_limits.on_demand {
            *market = true; // whether the engine holds a mark for the symbol
            if !(ref_price.is_finite() && ref_price > 0.0)
                || !(ctx.mark_price.is_finite() && ctx.mark_price > 0.0)
            {
                return Err(Self::refusal(RefusalOrderDenial::NoReferencePrice));
            }
        }
        // A priceless order's notional, below, is the mark's: the floor and the cap read it.
        if own_price.is_none()
            && !covered_reduce
            && (grid.min_notional.is_some() || limit.max_notional_per_order.is_some())
        {
            *market = true;
        }
        // NOTIONAL IS A MAGNITUDE, every factor ABSOLUTE: a COMBO's `price` is the SIGNED net
        // (`OrderCombo::net_limit`), NEGATIVE for a credit structure, which would trip
        // `min_notional` on every credit combo while `notional > cap` could never trip. It
        // includes the CONTRACT MULTIPLIER, as the margin calc below and `OrderBrokerSimulator::apply_fill`
        // do, so `min_notional` gates identically live and backtest for options and inverse perps.
        let notional = ctx.contract_value.order_notional(qty, ref_price);
        // ⚠ `min_notional` is the VENUE's floor, stated in the venue's own (QUOTE) currency, while
        // `notional` is in the ACCOUNT's (the contract value carries the rate). The comparison
        // converts the venue's number: `min_notional · ctx.quote_rate`, never the engine's. The rate
        // is exactly `1.0` for a symbol quoted in the account's currency, and `x · 1.0` is `x`. A notional its own float
        // product left dust under the floor MEETS it (the floor form of `vike_model::cap_on_step`, decision 0346), read
        // only under the plain floor ([`Self::past_cap_dust`]), as the caps below are.
        if let Some(min_notional) = grid.min_notional
            && !covered_reduce
            && min_notional * ctx.quote_rate > notional
            && Self::past_cap_dust(
                min_notional * ctx.quote_rate,
                notional,
                notional,
                grid.lot_size,
                ctx.contract_value,
                ref_price,
            )
        {
            // ⚠ A priceless order the gate cannot price (no price or trigger of its own, no usable mark) was
            // valued at ZERO above, which is no verdict on its SIZE: say what is missing, as the on-demand lane
            // does. The first market order of a labelled live engine whose price lane has not delivered a mark
            // yet read `below-min-notional` for 10.53 USD (the CI box, 2026-10-25). Only the NAME of a refusal moves:
            // the order was denied here already. An INVERSE contract's notional never reads the price, so its
            // floor stays a size verdict.
            if own_price.is_none()
                && !(ctx.mark_price.is_finite() && ctx.mark_price > 0.0)
                && ctx.contract_value.kind == vike_model::NotionalKind::Linear
            {
                return Err(Self::refusal(RefusalOrderDenial::NoReferencePrice));
            }
            return Err(Self::refusal(RefusalOrderDenial::BelowMinNotional));
        }

        // per-order notional cap. A COVERED reduce passes it, as it passes the floors and the account ceiling: a
        // position built from several orders is worth more than one order's cap, and its flatten is one order, so
        // this lane left a panic close open. An overshoot and a flagged add are no covered reduce and stay capped.
        // Past the cap by the float dust of its own product is AT the cap (`vike_model::cap_on_step`, decision 0346):
        // read only past the plain cap ([`Self::past_cap_dust`]), so an order under it pays one compare.
        if let Some(cap) = limit.max_notional_per_order
            && !covered_reduce
            && notional > cap
            && Self::past_cap_dust(notional, cap, cap, grid.lot_size, ctx.contract_value, ref_price)
        {
            return Err(Self::refusal(RefusalOrderDenial::OverMaxNotional));
        }

        // projected exposure cap — ONE SYMBOL at ONE VENUE, not the account: `ctx.position_size`
        // is the order symbol's own bucket (`Engine::gate_position_size`), and
        // `RiskLimits::max_total_exposure`'s doc carries the full statement. Pinned by
        // `crates/vike-execution/tests/risk/risk_lane_pricing.rs`'s
        // `max_total_exposure_is_scoped_to_one_venue_and_one_symbol`. Valued at `ctx.mark_price`
        // with the contract multiplier like its siblings, over `execution_quantity` (the lane the modify
        // double count was widest in). Computed ONCE and shared with the account lane below, so
        // the two ceilings can never disagree about what this order does to its own symbol. From
        // `position`, the bucket as a reduce's lot reads it: a covered close projects flat, no dust.
        let projected_symbol_notional = ctx
            .contract_value
            .gross_notional(position + request.side as f64 * execution_quantity, ctx.mark_price);
        // the projection is valued at the mark
        *market |= limit.max_total_exposure.is_some();
        // its float dust read only past the plain cap ([`Self::exposure_past_cap_dust`])
        if let Some(cap) = limit.max_total_exposure
            && projected_symbol_notional > cap
            && Self::exposure_past_cap_dust(
                projected_symbol_notional,
                cap,
                position,
                grid.lot_size,
                ctx.contract_value,
                ctx.mark_price,
            )
        {
            return Err(Self::refusal(RefusalOrderDenial::OverMaxExposure));
        }

        // ---- the OPEN-POSITION limits (OPT-IN; RISK-10, the owner's «1-6 agree» of 2026-12-28) ----
        // An order that is no covered reduce, on a symbol that would be one more past a stated limit, is refused:
        // `ctx.open_positions_excl_symbol` counts the account's OTHER symbols that hold a slot (gathered by the
        // engine only when a limit is stated), so an add to an open symbol at the limit passes and a modify is
        // never counted against itself. Before the account ceiling (the narrower question first) and marked as it
        // is: a lane twin's partner counts are never journaled, so a replay takes the recorded verdict. Limits that
        // state none test their kept byte ([`GateLimits`], counted by [`Self::arms_nothing`]) and read nothing more;
        // an answer not kept yet is counted out of line, so the lane never skips limits that state one
        // ([`Self::open_positions_refusal`]).
        if !covered_reduce && self.limits.open_positions_armed != Some(false) {
            let open = (side, ctx.open_positions_excl_symbol);
            let verdict =
                Self::open_positions_refusal(limit, &mut self.limits.open_positions_armed, open);
            // a refusal is past a stated limit: marked as an `Ok(true)` is
            *market |= !matches!(verdict, Ok(false));
            verdict?;
        }

        // ---- the ACCOUNT-AGGREGATE exposure cap (OPT-IN, RUST-NATIVE; see the module doc) ----
        // `ctx.account_exposure_excl_order` is every OTHER symbol's position plus every live
        // un-filled order but this one, folded once by the producer; nothing here walks a book.
        //
        // ⚠ THE REASON IS ITS OWN (`"over-account-exposure"`, not `"over-max-exposure"`): the two
        // ceilings are re-sized in different files, and a refusal naming the wrong one sends the
        // operator to widen a number that was not stopping them. ⚠ AFTER the per-symbol lane on
        // purpose: when both breach, the narrower ceiling is the more actionable answer. ⚠ A
        // COVERED REDUCE BYPASSES (the module doc argues it). Before the throttle and buying power,
        // like every veto. Unarmed, nothing below runs and no field of `ctx` is read.
        //
        // ⚠ THE REASON CARRIES THE TWO NUMBERS, unlike every bare-token reason above: the order
        // that trips an account ceiling is usually ordinary and the exposure sits in symbols the
        // operator is not looking at, so `"over-account-exposure"` alone could not tell a ceiling
        // too low from a book too big. The token stays FIRST (`starts_with` still classifies it);
        // fixed precision keeps it replay-stable.
        // the account's exposure is resolver-priced, and so is the projection added to it
        *market |= limit.max_account_exposure.is_some() && !covered_reduce;
        if let Some(cap) = limit.max_account_exposure
            && !covered_reduce
        {
            // ⚠ FAIL-CLOSED: the producer answers a non-finite figure when a position or live order
            // it had to count has no price (a restart's positions before the first quote). A book
            // that cannot be valued cannot be judged against the ceiling, so an order that is not a
            // covered reduce is denied until it can; `NaN > cap` is false, so this must be its own test.
            if !ctx.account_exposure_excl_order.is_finite() {
                return Err(RefusalExecutionRisk::AccountExposureUnpriced);
            }
            let projected = projected_symbol_notional + ctx.account_exposure_excl_order;
            if projected > cap
                && Self::past_cap_dust(
                    projected,
                    cap,
                    projected,
                    grid.lot_size,
                    ctx.contract_value,
                    ctx.mark_price,
                )
            {
                return Err(RefusalExecutionRisk::OverAccountExposure { projected, cap });
            }
        }

        // pre-trade buying-power check (RUST-NATIVE; LEAN BuyingPowerModel semantics), before the
        // throttle so a denied order never consumes a rate slot. A COVERED reduce bypasses: it
        // frees margin rather than consuming it, so charging it could deny the very exit that
        // releases the margin. An UNCOVERED order (flat book, overshooting reversal) opens
        // exposure whatever its flag, and faces buying power like any opening order.
        if let Some(initial_margin_requirement) = symbol_limits.initial_margin
            && !covered_reduce
        {
            *market = true; // equity, committed margin and the closing credit are resolver-priced
            // `execution_quantity`, not the wire qty ([`still_executable`]): `ctx.margin_used` already funds
            // the modified order's executed lots as POSITION.
            let order_margin = ctx.contract_value.initial_margin(
                ref_price,
                request.side as f64 * execution_quantity,
                1.0,
                initial_margin_requirement,
            );
            let free = vike_model::free_buying_power(
                ctx.equity,
                ctx.margin_used,
                ctx.closing_credit,
                limit.required_free_buying_power_percent,
            );
            // the free power is a float sum: an order's margin past it by that sum's dust fits (decision 0346), read
            // only when the plain free power does not fund it ([`Self::margin_fits_dust`])
            if !vike_model::has_sufficient_margin(free, order_margin)
                && !Self::margin_fits_dust(
                    free,
                    order_margin,
                    ctx,
                    ref_price,
                    grid.lot_size,
                    initial_margin_requirement,
                )
            {
                return Err(Self::refusal(RefusalOrderDenial::InsufficientMargin));
            }
        }

        // pre-trade market-impact veto (OPT-IN; RUST-NATIVE), before the throttle like the margin
        // check. Unarmed it does NO book work (`impact_veto` returns on `budget?`). A COVERED
        // reduce never impact-vetoes (`OrderBrokerSimulator::apply_fill`: closing fills always execute): a
        // flatten in a liquidity vacuum is when the book looks worst and the exit must go through.
        // Like the floors above: an uncovered REVERSAL is vetoable whole, and the capped flatten
        // (qty <= |position|) still bypasses, so no position is stranded.
        if let Some(b) = book
            && !covered_reduce
            && (limit.require_fillable || limit.max_slippage_bps.is_some())
        {
            *market = true; // the live L2 book
            // `execution_quantity` for the same reason as the lanes above. No modify reaches here today
            // (`check_modify` passes no book); spelled correctly so wiring one in later cannot
            // reintroduce the double count in this lane.
            let scope =
                take_scope(b, request.side, &request.order_type, price, request.peg.as_ref());
            if let Some(d) = scoped_impact_veto(
                b,
                scope,
                request.side,
                execution_quantity.abs(),
                limit.max_slippage_bps,
                limit.require_fillable,
                ctx.contract_value,
            ) {
                return Err(Self::refusal(d.denial()));
            }
        }

        // sliding-window throttle (only accepted orders consume a slot)
        if consume_throttle && !self.admit_throttle(ctx.now_ms) {
            return Err(Self::refusal(RefusalOrderDenial::RateLimited));
        }

        Ok(GridTerms { price, qty, trigger_price })
    }

    /// ATOMIC per-leg crossing for a COMBO order (combo-orders spec §5, conservative v1).
    ///
    /// A combo is ONE venue order carrying N legs (`OrderRequest::combo_legs`, `price` = the
    /// SIGNED net limit — NEGATIVE for a credit structure such as a short condor). The gate has
    /// no combo grid and no strategy-aware margin, so v1 prices the RISK off each leg's OWN mark:
    ///
    /// * every leg is crossed as a synthetic single-leg request — qty `|ratio| × combo_qty`, side
    ///   `sign(ratio) × combo_side`, `price`/`trigger_price` cleared so the leg's notional prices
    ///   off `leg_context(symbol).mark_price`;
    /// * **ALL legs must pass.** The FIRST failure denies the WHOLE combo with ONE verdict whose
    ///   reason names the failing leg (`"leg BTC-…-C: below-min-qty"`); no partial admission
    ///   exists, matching the atomic-reject FSM contract (spec §2);
    /// * the combo consumes **ONE** throttle slot, taken only after every leg passes;
    /// * the NET limit is deliberately NOT used for notional, and a defined-risk spread is
    ///   DOUBLE-COUNTED as naked legs ON PURPOSE: a combo must never pass a gate its naked legs
    ///   would fail.
    ///
    /// **The legs ACCUMULATE**, because `leg_context` is a per-symbol snapshot from BEFORE the combo
    /// and cannot know what earlier legs committed:
    ///
    /// * **buying power** — each admitted, non-reducing leg's initial margin (the SAME
    ///   [`vike_model::initial_margin`] the gate body uses, off its normalized qty) is added to the
    ///   next leg's `margin_used`;
    /// * **account-aggregate exposure** — each admitted leg's gross notional is added to the next
    ///   leg's [`RiskContext::account_exposure_excl_order`].
    ///
    /// A combo naming ONE symbol in two legs is refused whole (`repeated-leg-symbol (<symbol>)`):
    /// `OrderCombo::validate` refuses such a spec first (`ComboError::RepeatedLegSymbol`), so this is
    /// the belt for a hand-built request, because the per-leg books downstream (`leg_context` here,
    /// `OrderRecord::combo_leg_fills`) are keyed by symbol and its legs could not be told apart.
    ///
    /// **The wire owes the grid multiple.** A leg whose `|ratio| × qty` the leg's own grid would
    /// RESIZE (`check_inner` rounds it to the lot) refuses the whole combo
    /// (`leg <symbol>: off-grid-qty ...`): the request goes out VERBATIM, so a resized leg would leave
    /// the venue, or the paper book, the off-grid size the simulator refuses. Float noise of an
    /// on-grid size (0.3 on a 0.1 lot) is not a resize: it is on the lot by the one law of what is on a
    /// step (`vike_model::on_step`), and half a lot off a million lots is off it.
    ///
    /// Account-level facts (`trading_state`, `now_ms`) come from `ctx` and OVERRIDE `leg_context`'s: a
    /// `Reducing` account must not be laundered into `Active` by a closure that fills only
    /// per-symbol fields. A leg whose mark is missing (`0.0`), negative or NaN is DENIED
    /// (`"leg X: no-mark"`): a zero mark vacates every price-based limit at once.
    ///
    /// TODO(spec §5 / steal-list C3): position-group (strategy-aware) margin is a SEPARATE later
    /// epic. Not implemented here on purpose: this gate errs strictly high.
    ///
    /// On success the request is returned VERBATIM: the gate never rounds a net price it has no
    /// grid for (the adapter formats it to the combo instrument's tick).
    pub fn check_combo<F>(
        &mut self,
        request: &OrderRequest,
        ctx: &RiskContext,
        leg_context: F,
    ) -> RiskVerdict
    where
        F: Fn(vike_marketdata::Symbol) -> RiskContext,
    {
        let mut market = false;
        let verdict = self.judge_combo(request, ctx, leg_context, &mut market);
        self.read_market_data = market;
        verdict
    }

    /// [`Self::check_combo`]'s body; `market` is set once a leg's mark is read (every leg is priced at its own).
    fn judge_combo<F>(
        &mut self,
        request: &OrderRequest,
        ctx: &RiskContext,
        leg_context: F,
        market: &mut bool,
    ) -> RiskVerdict
    where
        F: Fn(vike_marketdata::Symbol) -> RiskContext,
    {
        // the "this is NOT a combo" sentinel (`build_combo` can never produce it)
        if request.combo_legs.is_empty() {
            return Self::deny(RefusalOrderDenial::NotACombo);
        }
        // the gate's one law of non-finite numbers, as `judge` applies it to a single order
        if let Some(terms) = Self::non_finite(request) {
            return Self::deny_as(RefusalExecutionRisk::Terms { terms });
        }
        // One symbol in two legs (see the doc above): refused, never counted.
        let legs = &request.combo_legs;
        if let Some(dup) =
            legs.iter().enumerate().find(|(i, l)| legs[..*i].iter().any(|e| e.symbol == l.symbol))
        {
            return Self::deny_as(RefusalExecutionRisk::RepeatedLegSymbol { symbol: dup.1.symbol });
        }
        if request.side != 1 && request.side != -1 {
            return Self::deny(RefusalOrderDenial::InvalidSide);
        }
        // A combo has no position of its own: `Halted` refuses it whole, `Reducing` judges its legs below.
        if let Err(denial) = trading_status_admits(&Self::status_of(ctx), OrderShape::Combo, None) {
            return Self::deny(denial);
        }
        // a non-finite size was refused above
        if request.qty <= 0.0 {
            return Self::deny(RefusalOrderDenial::NonPositiveSize);
        }

        // Running commitment of the legs admitted SO FAR (see the doc above): margin, and gross
        // notional added to the ACCOUNT.
        let mut committed_margin = 0.0f64;
        let mut committed_notional = 0.0f64;

        for leg in &request.combo_legs {
            // `OrderCombo::validate` rejects ratio 0 but a hand-built request can carry it; without
            // this it surfaces as a misleading `invalid-side` from the per-leg check.
            if leg.ratio == 0 {
                return Self::deny_as(Self::leg(
                    leg.symbol,
                    Self::refusal(RefusalOrderDenial::LegZeroRatio),
                ));
            }

            let base = leg_context(leg.symbol);
            *market = true;
            // `leg_context` is TOTAL: a missing mark comes back as 0.0, which passes every
            // price-based limit at any size. Refuse instead.
            if !base.mark_price.is_finite() || base.mark_price <= 0.0 {
                return Self::deny_as(Self::leg(
                    leg.symbol,
                    Self::refusal(RefusalOrderDenial::LegNoMark),
                ));
            }
            // `ctx` owns the trading state and the throttle clock (doc above); the account fields
            // carry the earlier legs' running commitment.
            let pos_before = base.position_size;
            let lctx = RiskContext {
                trading_state: ctx.trading_state,
                now_ms: ctx.now_ms,
                position_size: pos_before,
                margin_used: base.margin_used + committed_margin,
                account_exposure_excl_order: base.account_exposure_excl_order + committed_notional,
                ..base
            };

            let mut leg_request = request.clone();
            leg_request.symbol = vike_marketdata::Symbol::new(&leg.symbol);
            // sign law: selling the combo flips every leg (spec §1).
            leg_request.side = leg.side(request.side);
            leg_request.qty = leg.qty(request.qty);
            // the leg prices off its OWN mark: never off the (possibly negative) net.
            leg_request.price = None;
            leg_request.trigger_price = None;
            // a synthetic leg is a plain single-leg order, not a nested combo
            leg_request.combo_legs = Vec::new();
            // reduce_only is a PER-LEG fact, never inherited: a reduce_only combo whose legs open
            // new positions would launder each past buying power, the impact veto and `Reducing`.
            // Derived from the leg's projected book — exactly the direction clause of
            // `trading_status_admits`' `Reducing` rule.
            leg_request.reduce_only =
                pos_before != 0.0 && (f64::from(leg_request.side) * pos_before) < 0.0;

            // `0.0`: a synthetic leg is fresh, so nothing of it has executed.
            let v = self.check_inner(&leg_request, &lctx, None, false, 0.0);
            let Some(admitted) = v.request.filter(|_| v.ok) else {
                // The leg's own lane names the denial; the refusal says which leg it was. A refused verdict always
                // carries its refusal (`check_inner`).
                let refusal =
                    v.refusal.unwrap_or_else(|| Self::refusal(RefusalOrderDenial::Unstated));
                return RiskVerdict::denied(Self::leg(leg.symbol, refusal));
            };
            // The doc's grid rule: the leg goes out at the size it wanted, read on its lot by the one law of what is
            // on a step (`vike_model::position_on_lot`: float dust of a whole number of lots is those lots); any
            // other admitted size is a resize.
            if vike_model::position_on_lot(leg_request.qty, self.limits.lot_for(leg_request.symbol))
                != admitted.qty
            {
                let (qty, admitted) = (leg_request.qty, admitted.qty);
                return Self::deny_as(RefusalExecutionRisk::LegOffGridQty {
                    symbol: leg.symbol,
                    qty,
                    admitted,
                });
            }

            // Fold this leg into the running commitment off the gate's OWN normalized request and
            // the SAME margin fn `check_inner` used — one authority, not a second formula.
            // Reducing legs commit nothing (they are the margin bypass).
            let signed_quantity = f64::from(admitted.side) * admitted.qty;
            let pure_reduce = admitted.reduce_only
                || (signed_quantity * pos_before < 0.0 && pos_before.abs() >= admitted.qty.abs());
            if !pure_reduce
                && let Some(initial_margin_requirement) =
                    self.limits.initial_margin_for(admitted.symbol)
            {
                committed_margin += lctx
                    .contract_value
                    .initial_margin(
                        lctx.mark_price,
                        signed_quantity,
                        1.0,
                        initial_margin_requirement,
                    )
                    .abs();
            }
            // …and the ACCOUNT-exposure commitment: GROSS like the account fold it adds to; a
            // reducing leg adds nothing, mirroring the margin term above.
            if !pure_reduce {
                committed_notional +=
                    lctx.contract_value.gross_notional(signed_quantity, lctx.mark_price);
            }
        }

        // ONE slot for the whole combo, and only once every leg passed.
        if !self.admit_throttle(ctx.now_ms) {
            return Self::deny(RefusalOrderDenial::RateLimited);
        }

        RiskVerdict { ok: true, request: Some(request.clone()), refusal: None }
    }
}
