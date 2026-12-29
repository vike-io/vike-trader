//! Resolver-priced margin and exposure: a position's unrealized and price, the margin in use, the
//! account exposure, and the live-order walks the gate counts a resting order by.

use vike_model::InstrumentKey;
use vike_model::orders::client_id::OrderIdKey;

use crate::execution_engine::{Engine, ExecutionClient};
use crate::price_board::{PriceBoard, PriceBoardConfig, PriceBoardResolution};

use super::{ValuationSlot, resting_own_price};

#[cfg(doc)]
use crate::Account;

impl<C: ExecutionClient> Engine<C> {
    /// Resolver-priced unrealized PnL for ONE open position — the per-position law shared by
    /// [`Self::resolve_equity`] (display/publish) and [`Self::resolved_equity`] (decision
    /// paths). `Missing` -> `(0.0, None)`: the same silent-zero `equity_all` gives an unmarked
    /// position, counted by the callers that surface it. Takes the position's typed key, so the board
    /// finds the cell by key (`PriceBoard::resolve`'s answer).
    /// Position `i` of the walk is read through its dense slot ([`ValuationSlot`]) when `slots` holds one that is its own,
    /// else by key: the same cell and value, the same walk and product.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row.
    #[inline(always)]
    pub(super) fn resolve_position_unrealized(
        &self,
        slots: &[ValuationSlot],
        i: usize,
        key: InstrumentKey,
        entry: &crate::account::PositionEntry,
        config: &PriceBoardConfig,
    ) -> (f64, Option<crate::price_board::PriceSource>) {
        // Long/short for the side-aware quote comes from the SIGN of the folded size (as in
        // `vike_risk::margin_call`); the key's position side is only the bucket label (`Both`/`Long`/`Short`).
        let is_long = entry.size >= 0.0;
        let (cell, value) = self.position_inputs(slots, i, key);
        match PriceBoard::resolve_cell(cell, is_long, self.now_ms, config) {
            // Stale (a last-known price, returned ONLY under `PriceBoardConfig::stale_fallback`) is valued
            // exactly like Priced — a stale mark beats a silent zero — and its `source` still rides
            // through, so the position is NOT counted as missing.
            PriceBoardResolution::Priced { price: px, source, .. }
            | PriceBoardResolution::Stale { price: px, source, .. } => {
                // `Account::unrealized_at_key`'s product, with the value the slot (or the lookup) holds.
                (value.unrealized_pnl(entry.average_price, px, entry.size), Some(source))
            }
            PriceBoardResolution::Missing => (0.0, None),
        }
    }

    /// Resolver-priced valuation price for ONE open position — the scalar the margin lane and
    /// the margin-call sweep share with `Self::resolve_position_unrealized`: the SAME chain
    /// (mark -> side-aware quote -> last -> bar-close) with the SAME long/short convention (the
    /// SIGN of the folded size picks Bid/Ask — conservative liquidation-side valuation).
    /// `None` = `Missing`, which every caller treats as unpriceable. Cold / per-order path only.
    pub fn resolved_position_price(
        &self,
        key: InstrumentKey,
        size: f64,
        config: &crate::price_board::PriceBoardConfig,
    ) -> Option<f64> {
        match self.price_board.resolve(key, size >= 0.0, self.now_ms, config) {
            crate::price_board::PriceBoardResolution::Priced { price: px, .. }
            | crate::price_board::PriceBoardResolution::Stale { price: px, .. } => Some(px),
            crate::price_board::PriceBoardResolution::Missing => None,
        }
    }

    /// Resolver-priced margin-in-use — [`Account::margin_in_use_priced`] with the resolver as the
    /// price input, so the margin side of every ratio/free-BP/liquidation comparison shares
    /// [`Self::resolved_equity`]'s price basis (the one-price law). Callers pass the rate closure.
    /// A `Missing` resolution excludes the position. Cold / per-order path only.
    pub fn resolved_margin_in_use_by(
        &self,
        config: &crate::price_board::PriceBoardConfig,
        rate_of: impl Fn(&crate::account::PositionKey, &crate::account::PositionEntry) -> Option<f64>,
    ) -> f64 {
        self.account.margin_in_use_priced(
            |(key, _side), p| self.resolved_position_price(*key, p.size, config),
            rate_of,
        )
    }

    /// **THE margin a gate judges an order against**: [`Self::cross_margin_in_use`] plus
    /// [`Self::live_order_margin`], for the single order (`risk_context`) and each leg of a combo
    /// (`vike_core`'s `apply/combo.rs`), so a combo cannot pass buying power its naked legs are refused.
    /// `initial_margin_requirement` is the rate a symbol with no rate of its own falls back to (the judged order's symbol's),
    /// `judging` the order client id of the order being judged. Cold path: per order.
    pub fn gate_margin_used(
        &self,
        config: &crate::price_board::PriceBoardConfig,
        initial_margin_requirement: f64,
        judging: &OrderIdKey,
    ) -> f64 {
        self.cross_margin_in_use(config, initial_margin_requirement)
            + self.live_order_margin(config, initial_margin_requirement, judging)
    }

    /// The POSITION half of [`Self::gate_margin_used`]: the fold of [`Self::resolved_margin_in_use_by`], each
    /// position at its OWN per-symbol initial margin, falling back to `fallback_initial_margin` (never skipped). POOL (the liquidation
    /// law's partition, mirroring `check_margin_call_priced`): CROSS positions consume the shared equity a gate admits
    /// against; an Isolated position has its own wallet, so counting it would DOUBLE-CHARGE a mixed account.
    ///
    /// ⚠ **A holding an `Authoritative` equity values WHOLE is charged at its whole value** (rate 1,
    /// [`Account::margin_is_whole_value`]): a `Cash` coin, and a long whose premium the figure paid. Equity holds it at the
    /// mark (`Account::paid_at_balance_sync`), so left out it would back new orders a second time: binance spot with
    /// USDT 100 and 1 BTC would admit a buy of 100 plus the BTC, which the venue refuses. Charged whole, the free buying
    /// power is the cash, as it was while equity left the holding out. The part the venue no longer holds
    /// (`Account::paid_kept_fraction`) is charged nothing: equity counts none of it. A `Delta` book (paper, a backtest)
    /// leaves a `Cash` holding out as before: its equity is seed plus PnL. `vike_core`'s `snapshot::build` publishes it as
    /// `margin_used`.
    pub fn cross_margin_in_use(
        &self,
        config: &crate::price_board::PriceBoardConfig,
        fallback_initial_margin: f64,
    ) -> f64 {
        self.resolved_margin_in_use_by(config, |(key, _side), p| {
            if self.account.margin_is_whole_value(key.symbol, p) {
                // what the venue still holds of it: equity counts nothing of a gone coin
                return Some(self.account.paid_kept_fraction(key.symbol, p));
            }
            p.margin_mode.is_cross().then(|| {
                // by the position's handle: no text read
                self.gate.limits.initial_margin_for(key.symbol).unwrap_or(fallback_initial_margin)
            })
        })
    }

    /// **What this ACCOUNT already has on that the gate is not about to re-project** — the producer
    /// of [`vike_risk::RiskContext::account_exposure_excl_order`], so all that
    /// [`vike_model::RiskLimits::max_account_exposure`] knows about the book it caps. TWO halves:
    ///
    /// 1. **OPEN POSITIONS**, gross, every symbol of this account except `exclude_symbol` — the
    ///    order's own, which the gate re-adds PROJECTED (see the ctx field's doc).
    /// 2. **LIVE, UN-FILLED ORDERS**, gross over each one's REMAINING quantity, every order of this
    ///    engine except `judging` — the one being judged, which the gate projects itself.
    ///
    /// ⚠ **Without the second half the ceiling is bypassable by an arbitrary multiple** — the hole
    /// `Self::live_order_margin` closes for buying power: a maker resting quotes on ten symbols
    /// would see the same pre-order exposure ten times and pass every check until the fills landed.
    ///
    /// The position fold is `Account::gross_notional_priced` fed [`Self::resolved_position_price`]
    /// (the one price basis of the equity, margin and per-symbol exposure lanes). GROSS: a
    /// hedge-mode LONG/SHORT pair sums both legs, because exposure is what the account holds, not
    /// what it nets to.
    ///
    /// **Four skips, each a classification rather than an omission:**
    ///
    /// * `exclude_symbol`'s POSITION — re-added PROJECTED by the gate; a `None` from the price
    ///   closure (the "caller declined to price" arm `gross_notional_priced` documents).
    /// * **a FOREIGN-VENUE position row** (it reached the map through a reconcile report;
    ///   `crates/vike-execution/tests/risk/risk_lane_pricing.rs`'s
    ///   `max_total_exposure_is_scoped_to_one_venue_and_one_symbol` shows the shape): positions
    ///   that do NOT share a wallet, so summing them would refuse orders on collateral the venue
    ///   never sees.
    /// * **the order being JUDGED** (`judging`, by order-client-id). On a submit it is not in the
    ///   registry; on a modify ([`Self::modify_order`] judges the PROJECTED request under the
    ///   resting order's order client id) it is, and counting it as well would refuse a modify at a ceiling
    ///   the same order was admitted under — the double count `still_executable` was written for.
    /// * **a COVERED REDUCE** (`vike_model::is_covered_reduce`, the predicate the floor and margin
    ///   bypasses read): a resting order that shrinks a position adds no exposure.
    ///
    /// ⚠ **The judged SYMBOL's resting orders ARE counted while its POSITION is not**: the position
    /// is re-added projected and resting orders are projected by nothing, so this is the only way
    /// to neither double-count the one nor drop the other.
    ///
    /// ⚠ **An UNPRICEABLE position or order makes the answer [`f64::INFINITY`] — FAIL-CLOSED.** A
    /// book we cannot value is not a small book: counting it as 0.0 let an order pass the ceiling by
    /// any multiple while a restart's positions on an ADMITTED symbol had no mark yet (marks are not
    /// restored, and nothing re-seeds one until the first quote). The gate reads a non-finite figure
    /// as `account-exposure-unpriced` and denies every order that is not a covered reduce; a closing
    /// order is never held back, and the denial lifts by itself on the first quote. (The margin fold
    /// keeps its own unpriceable-is-0 rule: that is the buying-power lane's, not this ceiling's.)
    /// [`Self::missing_marks`] names the positions that lack a price.
    ///
    /// **A resting LIMIT, STOP, STOP-LIMIT or TAKE-PROFIT order is priceable while its symbol has no
    /// market price: it counts at its OWN limit or trigger** ([`resting_own_price`]). A closed market
    /// quotes nothing, so the first resting order used to pass against an empty book and the second saw
    /// the first as unbounded: one resting order per account. The market's price is always read first,
    /// so an open market is unchanged; a MARKET order (no price of its own) and a position with no mark
    /// stay unpriced and the sum stays infinite for them.
    ///
    /// Cold path: per-order, called ONLY when the ceiling is armed — no logging, no allocation.
    pub fn resolved_account_exposure_excluding(
        &self,
        exclude_symbol: &str,
        judging: &OrderIdKey,
        config: &crate::price_board::PriceBoardConfig,
    ) -> f64 {
        let unpriced = std::cell::Cell::new(false);
        let positions = self.account.gross_notional_priced(|(key, _side), p| {
            if key.symbol.as_str() == exclude_symbol || key.venue != self.venue {
                return None;
            }
            let px = self.resolved_position_price(*key, p.size, config);
            unpriced.set(unpriced.get() || px.is_none());
            px
        });
        if unpriced.get() {
            return f64::INFINITY;
        }
        positions + self.live_order_notional(judging, config)
    }

    /// **How many OTHER symbols of this account hold a slot** — the producer of
    /// [`vike_risk::RiskContext::open_positions_excl_symbol`], all that the open-position limits
    /// ([`vike_model::RiskLimits::open_positions_max`], `open_long_max`, `open_short_max`; RISK-10) know about the
    /// book they count. A symbol holds a slot while one of these holds it, a LONG slot while one of them is long and
    /// a SHORT slot while one is short:
    ///
    /// 1. **a POSITION row** of this account at this engine's venue whose size is not zero, the slot's side its
    ///    sign (a foreign-venue row is skipped, as [`Self::resolved_account_exposure_excluding`] skips it);
    /// 2. **a LIVE order that can still open** ([`Self::counted_remaining`], the one rule the exposure and margin
    ///    walks count by: every order but `judging` whose status is live, less a covered reduce and a dead remainder),
    ///    a buy long and a sell short, a live combo leg by leg ([`Self::counted_legs`]);
    /// 3. **the judged COMBO's other legs** (`combo`, `vike_core`'s per-leg gather), each counted as a live combo's
    ///    leg is, so a leg is judged with the legs beside it.
    ///
    /// `exclude` is the judged order's symbol: everything on it is outside every count, so an add to an open symbol
    /// takes no new slot and a modify is never counted against itself. A symbol held both ways (a hedge-mode account)
    /// is one slot, one long and one short. A pending exit frees nothing: the slot is free once the position is flat
    /// and no committed order is left on the symbol. The lane twin's partner is the caller's to add
    /// ([`Self::sibling_open_positions`]).
    ///
    /// How often: once per judged order on an engine whose `[risk]` states an open-position limit (a combo: once per
    /// leg), and once per `EXPOSURE_PAIR_TICK_MS` per lane twin pair that states one; never otherwise, never per bar,
    /// tick, quote or fill, never at a snapshot publish. No allocation, no logging.
    #[cold]
    #[inline(never)]
    pub fn open_positions_excluding(
        &self,
        exclude: vike_marketdata::Symbol,
        judging: &OrderIdKey,
        combo: Option<&vike_model::OrderRequest>,
    ) -> vike_risk::RiskOpenPositions {
        use vike_model::events::PositionSide::{Both, Long, Short};
        let mut open = vike_risk::RiskOpenPositions::default();
        let count = |n: &mut u16, yes: bool| *n = n.saturating_add(u16::from(yes));
        // What a symbol's position rows hold: (a slot, a long slot, a short slot).
        let held = |symbol| {
            let sizes = [Both, Long, Short].map(|side| self.position_size_of_key(symbol, side));
            (
                sizes.iter().any(|s| *s != 0.0),
                sizes.iter().any(|s| *s > 0.0),
                sizes.iter().any(|s| *s < 0.0),
            )
        };
        // 1. The rows: each symbol counted once, at the first of its rows that holds it (in the order Both, Long, Short).
        for ((key, side), p) in &self.account.positions {
            if key.venue != self.venue || key.symbol == exclude || p.size == 0.0 {
                continue;
            }
            let first = [Both, Long, Short]
                .into_iter()
                .find(|s| self.position_size_of_key(key.symbol, *s) != 0.0);
            if first != Some(*side) {
                continue;
            }
            let (_, long, short) = held(key.symbol);
            count(&mut open.all, true);
            count(&mut open.long, long);
            count(&mut open.short, short);
        }
        // 2 and 3. The committed orders' slots, `(symbol, long)` each, in one fixed order: the live orders (a combo's
        // legs in turn), then the judged combo's legs.
        let walk = |f: &mut dyn FnMut(vike_marketdata::Symbol, bool)| {
            for mo in self.registry.live() {
                let Some(remaining) = self.counted_remaining(mo, judging) else {
                    continue;
                };
                if mo.request.combo_legs.is_empty() {
                    f(mo.request.symbol, mo.request.side > 0);
                    continue;
                }
                for (symbol, signed, _) in self.counted_legs(mo.request, remaining) {
                    f(symbol, signed > 0.0);
                }
            }
            if let Some(combo) = combo {
                for (symbol, signed, _) in self.counted_legs(combo, combo.qty) {
                    f(symbol, signed > 0.0);
                }
            }
        };
        let mut at = 0usize;
        walk(&mut |symbol, long| {
            let this = at;
            at += 1;
            if symbol == exclude {
                return;
            }
            let (row, row_long, row_short) = held(symbol);
            let row_side = if long { row_long } else { row_short };
            if row && row_side {
                return; // its position holds both slots this order would
            }
            // An order on a symbol no row holds (on its side) counts unless an earlier committed order on the symbol
            // (on its side) did.
            // shortcut: quadratic over committed live orders on flat symbols, move to a kept scratch when an account
            // with a count limit rests hundreds of orders
            let (mut earlier, mut earlier_side, mut seen) = (false, false, 0usize);
            walk(&mut |s, l| {
                if seen < this && s == symbol {
                    earlier = true;
                    earlier_side |= l == long;
                }
                seen += 1;
            });
            count(&mut open.all, !row && !earlier);
            let side_slot = !row_side && !earlier_side;
            count(if long { &mut open.long } else { &mut open.short }, side_slot);
        });
        open
    }

    /// Σ gross notional of this engine's OWN **live, un-filled** orders — the in-flight half of
    /// [`Self::resolved_account_exposure_excluding`], and the exposure twin of
    /// [`Self::live_order_margin`]: the same skips (the judged order client id, a non-live status, a
    /// non-finite or non-positive remainder, a covered reduce) without the
    /// initial-margin rate, each survivor contributing `remaining × price × unit` (an inverse contract: `remaining × unit`)
    /// (`vike_model::gross_notional`). WHICH orders the two walks see is ONE rule,
    /// [`Self::counted_remaining`]: a divergence there would make the margin and exposure lanes
    /// disagree about one book. The ONE difference is
    /// on purpose: a counted order with no price is [`f64::INFINITY`] here (fail-closed, see
    /// [`Self::resolved_account_exposure_excluding`]), where the margin walk skips it. "No price" means
    /// no market price AND no price of its own ([`resting_own_price`]): a resting limit or stop is
    /// counted at its limit or trigger while its symbol is unquoted. A live COMBO counts each leg at that
    /// leg's own price and contract value ([`Self::counted_legs`]); a leg has no price of its own, so an
    /// unpriced leg is infinite.
    fn live_order_notional(
        &self,
        judging: &OrderIdKey,
        config: &crate::price_board::PriceBoardConfig,
    ) -> f64 {
        let mut open = 0.0;
        for mo in self.registry.live() {
            let Some(remaining) = self.counted_remaining(mo, judging) else {
                continue;
            };
            if !mo.request.combo_legs.is_empty() {
                for (symbol, signed, qty) in self.counted_legs(mo.request, remaining) {
                    // A leg has no price of its own (the net limit is the combo's): unpriced is unbounded.
                    let leg = InstrumentKey { venue: mo.request.venue, symbol };
                    let Some(px) = self.resolved_position_price(leg, signed, config) else {
                        return f64::INFINITY;
                    };
                    open += self.account.contract_value_of_key(symbol).gross_notional(qty, px);
                }
                continue;
            }
            let signed = mo.request.side as f64 * remaining;
            // The market's price, else (a closed market: nothing quoted since boot) the order's OWN
            // limit or trigger. Only the unpriced fall through to fail-closed.
            let key = InstrumentKey { venue: mo.request.venue, symbol: mo.request.symbol };
            let Some(px) = self
                .resolved_position_price(key, signed, config)
                .or_else(|| resting_own_price(mo.request))
            else {
                return f64::INFINITY;
            };
            open +=
                self.account.contract_value_of_key(mo.request.symbol).gross_notional(remaining, px);
        }
        open
    }

    /// Σ initial margin of this engine's OWN **live, un-filled** order exposure — the commitment
    /// term of `RiskContext::margin_used`. ⚠ Counting open POSITIONS only overstates free buying
    /// power by every order in flight: the second of two orders submitted before the first fills
    /// is judged as though the first committed nothing. The backtest counts its pending orders
    /// (`OrderBrokerSimulator::margin_in_use_pending_aware`); this mirrors `RiskGate::check_combo`'s
    /// `committed_margin` rather than adding a second commitment model.
    ///
    /// Every term matches the POSITION fold in `Account::margin_in_use_priced`
    /// (`|qty| * px * unit * initial_margin`), through the SAME `resolved_position_price` resolver and
    /// the SAME per-symbol `initial_margin_for` fallback, so the two halves of `margin_used` cannot drift.
    ///
    /// ⚠ Skips reduce-shaped orders via `vike_model::is_covered_reduce` (the floor bypass's
    /// predicate): an order that shrinks a position commits no NEW margin, and charging it would
    /// deny flattens during a drawdown. Unpriceable orders contribute 0, like the position fold.
    /// A live COMBO commits each leg at that leg's own price, contract value and initial margin (`Self::counted_legs`),
    /// an unpriceable leg 0.
    ///
    /// ⚠ `judging` is the order-client-id of the order being GATED, and excluding it is
    /// load-bearing: on a MODIFY it IS in the registry, and charging its existing commitment
    /// while judging its new size double-counts it (`partial_fill_modify_accounting.rs`'s
    /// `the_buying_power_lane_charges_only_what_can_still_execute` pins it). Inert on a SUBMIT.
    ///
    /// Per order on the gate, off the `p99 < 10µs` per-message fold. ⚠ ALSO PER PUBLISH with the margin lane
    /// armed (`vike_core`'s `snapshot::build`, the published `free_buying_power`, `judging` empty), inside the gated hop:
    /// no allocation and no logging here, and a book with no live order is zero steps of this loop: the walk
    /// reads the registry's live index ([`crate::execution_engine::OrderRegistryOrders::live`]), never the ended orders.
    pub fn live_order_margin(
        &self,
        config: &crate::price_board::PriceBoardConfig,
        initial_margin_requirement: f64,
        judging: &OrderIdKey,
    ) -> f64 {
        let rate = |symbol| {
            self.gate.limits.initial_margin_for(symbol).unwrap_or(initial_margin_requirement)
        };
        self.live_order_margin_on(config, rate, judging, |_| true)
    }

    /// [`Self::live_order_margin`] over the orders, and a combo's legs, on the symbols `on` keeps, each at the margin
    /// `rate` its symbol answers: a paper spot buy's free cash ([`Self::cash_overbuy_denial`]) counts its derivatives'
    /// orders at their margin (`vike_risk::cash_margin_rate`) and its spot buys at their cost, never both. The same
    /// fold in the same order, so `on` keeping every symbol at the gate's rate is that function.
    pub(in crate::execution_engine) fn live_order_margin_on(
        &self,
        config: &crate::price_board::PriceBoardConfig,
        rate: impl Fn(vike_marketdata::Symbol) -> f64,
        judging: &OrderIdKey,
        on: impl Fn(&str) -> bool,
    ) -> f64 {
        let mut used = 0.0;
        for mo in self.registry.live() {
            let Some(remaining) = self.counted_remaining(mo, judging) else {
                continue;
            };
            if !mo.request.combo_legs.is_empty() {
                for (symbol, signed, qty) in self.counted_legs(mo.request, remaining) {
                    if !on(&symbol) {
                        continue;
                    }
                    let leg = InstrumentKey { venue: mo.request.venue, symbol };
                    if let Some(px) = self.resolved_position_price(leg, signed, config) {
                        used += self.account.contract_value_of_key(symbol).gross_notional(qty, px)
                            * rate(symbol);
                    }
                }
                continue;
            }
            let symbol = mo.request.symbol;
            if !on(&symbol) {
                continue;
            }
            let signed = mo.request.side as f64 * remaining;
            let key = InstrumentKey { venue: mo.request.venue, symbol };
            let Some(px) = self.resolved_position_price(key, signed, config) else {
                continue;
            };
            used += self.account.contract_value_of_key(symbol).gross_notional(remaining, px)
                * rate(symbol);
        }
        used
    }

    /// WHICH orders [`Self::live_order_notional`] and [`Self::live_order_margin`] count, ONE rule so
    /// the exposure and margin lanes cannot disagree about one book: every order but the judged order client id
    /// whose status is live, then [`vike_risk::committed_quantity`], the rule of how much of it counts (a reduce read on
    /// the symbol's grid lot, which it asks only of an order within float dust of the position), which the backtest's
    /// `OrderBrokerSimulator` folds ask too; `None` skips it.
    ///
    /// A live COMBO is counted leg by leg after this test ([`Self::counted_legs`]): its own `symbol` is empty.
    ///
    /// `inline(always)`: live path, runtime_latency only; no F0 row. The gate calls both walks per order, and
    /// each held this test inline before it was shared.
    #[inline(always)]
    fn counted_remaining(
        &self,
        mo: crate::execution_engine::OrderFigures<'_>,
        judging: &OrderIdKey,
    ) -> Option<f64> {
        if mo.request.order_client_id == *judging || !mo.status.is_live() {
            return None;
        }
        vike_risk::committed_quantity(
            mo.request.qty - mo.filled_qty,
            mo.request.side,
            self.cover_position_size_of_key(
                mo.request.symbol,
                mo.request.reduce_only,
                mo.request.side,
                &mo.request.order_client_id,
            ),
            || self.gate.limits.lot_for(mo.request.symbol),
        )
    }

    /// A live COMBO's legs as the plain orders both walks count, since the combo's own `symbol` is empty
    /// (`vike_model::build_combo`): `(symbol, signed qty, qty)` per leg, `|ratio| × remaining` on the side
    /// `side × sign(ratio)` (`vike_model::OrderComboLeg::qty` and `OrderComboLeg::side`), a covered-reduce leg left out as
    /// [`vike_risk::committed_quantity`] leaves out a plain one (a leg carries no `reduce_only`). No allocation.
    fn counted_legs<'a>(
        &'a self,
        request: &'a vike_model::OrderRequest,
        remaining: f64,
    ) -> impl Iterator<Item = (vike_marketdata::Symbol, f64, f64)> + 'a {
        request.combo_legs.iter().filter_map(move |leg| {
            let side = leg.side(request.side);
            let qty = vike_risk::committed_quantity(
                leg.qty(remaining),
                side,
                self.gate_position_size_of_key(leg.symbol),
                || self.gate.limits.lot_for(leg.symbol),
            )?;
            Some((leg.symbol, side as f64 * qty, qty))
        })
    }
}
