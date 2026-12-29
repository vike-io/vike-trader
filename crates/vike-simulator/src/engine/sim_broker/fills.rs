//! Fill application: the PIT grid and the fee, the shared fold, and the two settlement lanes; after a run, its
//! trades' excursions by the shared law.

use vike_model::{
    ContractValue, Fill, FillKind, FillMode, OrderCommissions, OrderResting, RefusalBacktestFill,
    Trade, TradeFold,
};

use vike_fills::broker_sim::{adverse_fill_price, commission, commission_on_underlying};

use crate::refusals::push_drop;

use super::ledger_events::LedgerEventKind;
#[cfg(doc)]
use super::params::StrategyEngineConfig;
use super::state::{
    OrderBrokerSimulator, OrderBrokerSimulatorSymbolState, SettlementFill, SettlementVariation,
};

/// The cash a fill leaves: the fee out (transaction cost), then the signed notional (a coin leg on an
/// inverse contract, [`ContractValue::cash_leg`]). THE fill's cash step ([`OrderBrokerSimulator::fold_fill`]), which
/// the cash rules read; the equity is the live core's law (`OrderBrokerSimulator::equity_now`), not this ledger.
#[inline]
pub(crate) fn fill_cash(cash: f64, value: ContractValue, delta: f64, price: f64, fee: f64) -> f64 {
    (cash - fee) - value.cash_leg(delta, price)
}

/// One fill's final terms ([`OrderBrokerSimulator::fill_terms`]). `size` is `0.0` when the grid refuses it whole.
pub(crate) struct FillTerms {
    pub(crate) size: f64,
    pub(crate) price: f64,
    pub(crate) fee: f64,
    /// What the grid or the cash rule refused of it (its row in [`OrderBrokerSimulator::dropped`]) and the size
    /// refused.
    pub(crate) refused: Option<(RefusalBacktestFill, f64)>,
    /// Whether [`StrategyEngineConfig::slippage_amount`] hit its floor ([`vike_fills::broker_sim::adverse_fill_amount`]):
    /// counted by [`OrderBrokerSimulator::apply_fill`] alone, as the fraction's floor is.
    pub(crate) amount_floored: bool,
    /// The order's fees once this fill books ([`OrderBrokerSimulator::apply_order_fill`]).
    pub(crate) order: OrderCommissions,
}

impl OrderBrokerSimulator {
    // --- fill application (called by the engine dispatchers) ---

    /// Apply one fill; returns `None` when the PIT grid gates the fill (an opening/increasing
    /// fill below `min_qty`/`min_notional`, or a dust size after step-rounding) — the caller
    /// must treat `None` as "no fill happened" and skip `fire_on_fill`. `limit_bounded` is the
    /// order's [`vike_model::OrderResting::is_limit_bounded`] (`false` for a forced close).
    /// The fill is its order's only one: a forced close, or a combo leg, whose order leaves the book
    /// whole. Its order carries no sizer weight, so a grid refusal records `0.0` there, as every
    /// weightless push into [`OrderBrokerSimulator::dropped`] does, and no limit price of its own
    /// holds its impact (a combo's limit bounds the legs together).
    pub(crate) fn apply_fill(
        &mut self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        ts: i64,
        is_maker: bool,
        limit_bounded: bool,
    ) -> Option<Fill> {
        let fresh = &mut OrderCommissions::default();
        let bound = (limit_bounded, None);
        self.apply_order_fill(si, side_sign, size, price, 0.0, ts, is_maker, bound, fresh)
    }

    /// The next engine-local order identity ([`vike_model::OrderResting::qid`]), never handed out
    /// twice in a run: the queue model's stamp and a rested remainder's ([`Self::order_commissions`]). In a
    /// portfolio run it carries the current mount (`mounts.rs`; `0` adds nothing).
    pub(crate) fn next_queue_id(&mut self) -> u64 {
        let id = self.queue_id_sequence | self.mount_bits();
        self.queue_id_sequence += 1;
        id
    }

    /// What the order `qid` has been charged so far ([`Self::order_commissions`]); nothing for an order
    /// with no fill yet, or no `qid`.
    pub(crate) fn order_fees_of(&self, qid: u64) -> OrderCommissions {
        self.order_commissions.get(&qid).map_or_else(OrderCommissions::default, |e| e.1)
    }

    /// After a fill of the order `qid` on `si`: its `fees` are kept while an order of that `qid`
    /// still rests there, and dropped once none does (filled whole, its remainder dropped). Keeping
    /// one drops the entries of every order that left the book since (a cancel, an expiry), so the
    /// table never holds more than the resting orders that filled in part. `qid` 0 has no entry.
    pub(crate) fn note_order_fees(&mut self, si: usize, qid: u64, fees: OrderCommissions) {
        if qid == 0 {
            return;
        }
        let rests = |st: &OrderBrokerSimulatorSymbolState, qid: u64| {
            st.pending.iter().any(|o| o.qid == qid)
        };
        if rests(&self.symbol[si], qid) {
            let symbol = &self.symbol;
            self.order_commissions.retain(|q, (s, _)| rests(&symbol[*s], *q));
            self.order_commissions.insert(qid, (si, fees));
        } else {
            self.order_commissions.swap_remove(&qid);
        }
    }

    /// [`Self::apply_fill`] of a fill whose order may fill in pieces: `order` is what the order
    /// filled and was charged before it ([`Self::order_fees_of`]), advanced when the fill books, so
    /// a per-order fee minimum is charged once (`vike_fills::broker_sim::commission`). `weight` is
    /// the order's [`vike_model::OrderResting::weight`], what a grid refusal records in
    /// [`OrderBrokerSimulator::dropped`]. `(limit_bounded, bound_by)` is whether a limit bounds the
    /// order and the order whose limit holds its impact ([`Self::slippage_for`]'s).
    pub(crate) fn apply_order_fill(
        &mut self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        weight: f64,
        ts: i64,
        is_maker: bool,
        (limit_bounded, bound_by): (bool, Option<&OrderResting>),
        order: &mut OrderCommissions,
    ) -> Option<Fill> {
        // Bound to a local so the saturation can be COUNTED without pricing the fill twice; the
        // value handed to `adverse_fill_price` is the same `f64` the one-liner passed before, so
        // the fill price is byte-identical on every input that did not already invert.
        let (slip, impact_skipped) =
            self.slippage_for(si, side_sign, size, price, ts, is_maker, bound_by);
        if vike_fills::broker_sim::adverse_move_saturates(side_sign, slip) {
            self.slippage_saturations += 1;
        }
        // Counted HERE and nowhere else, for the reason both counters' docs give: the cash
        // pre-check in `StrategyEngine` prices this same fill a second time.
        if impact_skipped {
            self.impact_unpriced += 1;
        }
        let t =
            self.fill_terms(si, side_sign, size, price, slip, ts, is_maker, limit_bounded, *order);
        if t.amount_floored {
            self.slippage_saturations += 1;
        }
        if let Some((why, refused)) = t.refused {
            push_drop(&mut self.dropped, &self.symbols[si], &why, refused, weight);
            // A refusal with a size left is a split flip. See `OrderBrokerSimulator::below_min_reversals`.
            if t.size > 0.0 {
                self.below_min_reversals += 1;
            }
        }
        if t.size <= 0.0 {
            return None; // refused whole, or step-rounding zeroed a dust size
        }
        if self.shortfall_cover.is_some()
            && vike_model::is_reducing_direction(side_sign, self.symbol[si].pos.size)
        {
            self.shortfall_reduced[si] = Some((self.step, side_sign));
        }
        *order = t.order;
        // a close point's fill is stamped at its bar's END; its price, gates, grid and impact window read `ts`, the bar
        let stamp = if self.fill_mode == FillMode::Close {
            vike_marketdata::interval::bar_close(ts, self.inputs.bar_ms())
        } else {
            ts
        };
        Some(self.fold_fill(si, side_sign, t.size, t.price, stamp, is_maker, t.fee, false))
    }

    /// What a fill of `size` at the raw `price` finally IS: slippage `slip`, then the fixed
    /// [`StrategyEngineConfig::slippage_amount`], then the PIT grid, then the fee. PURE: [`Self::apply_fill`]
    /// books the answer and keeps the counters, and the cash pre-check of
    /// `StrategyEngine::fill_step_gated` judges the same answer, so a gate cannot pass what the fill
    /// then charges more for. The fixed amount is keyed on `limit_bounded`, never on `is_maker`: a
    /// stop-limit filling on its trigger event is a taker whose limit still bounds it. `order` is the
    /// order's fees before this fill ([`Self::apply_order_fill`]).
    pub(crate) fn fill_terms(
        &self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        slip: f64,
        ts: i64,
        is_maker: bool,
        limit_bounded: bool,
        mut order: OrderCommissions,
    ) -> FillTerms {
        let price = adverse_fill_price(price, side_sign, slip);
        let (price, amount_floored) = vike_fills::broker_sim::adverse_fill_amount(
            price,
            side_sign,
            self.slippage_amount,
            limit_bounded,
        );
        let (size, price, refused) = match self.grid_for(si, ts) {
            None => (size, price, None),
            Some(f) => {
                let price = f.round_price(price);
                let rounded = vike_model::round_to(size, vike_model::nz_step(f.step_size));
                let pos = self.symbol[si].pos.size;
                // Reject only OPENING/increasing fills — a closing fill must always execute so a
                // position is never stranded below-min.
                let opening = !vike_model::is_reducing_direction(side_sign, pos);
                // The SIGNED product (`ContractValue::signed_notional`: linear `rounded·price·u`,
                // inverse `rounded·u`, the price never entering), NOT `order_notional`, which takes
                // the magnitude of all three factors: on a negative-priced instrument the signed
                // product is negative and the opening fill is dropped where the magnitude could
                // clear the floor, so the magnitude form would be a FILL-DECISION change.
                //
                // ⚠ Hoisted ABOVE the opening/closing split so the floor verdict is spelled ONCE
                // and both branches below read it. Pure arithmetic with no side effects, so
                // computing it on the closing path too is byte-identical.
                //
                // In the QUOTE currency, the one the venue states its floor in: a converted symbol's
                // ledger value would compare a ledger amount with the venue's number (decision 0183, item 3).
                //
                // A notional its own float product left dust under the floor MEETS it, as at the gate (the floor form
                // of `vike_model::cap_on_step`, decision 0346), its lot's worth read inside the armed lane.
                let value = self.quote_value_of_index(si);
                let notional = value.signed_notional(rounded, price);
                let lot_worth = || value.signed_notional(f.step_size.max(0.0), price);
                let floor = if f.min_qty > 0.0 && rounded < f.min_qty {
                    Some(RefusalBacktestFill::MinQty)
                } else if f.min_notional > 0.0
                    && f.min_notional > vike_model::cap_on_step(notional, notional, lot_worth())
                {
                    Some(RefusalBacktestFill::MinNotional)
                } else {
                    None
                };
                if opening {
                    match floor {
                        Some(reason) => (0.0, price, Some((reason, rounded))),
                        None => (rounded, price, None),
                    }
                } else if let Some(reason) = floor
                    && rounded.abs() > pos.abs()
                {
                    // A below-min REVERSAL: it EXCEEDS the position, so it flips through flat and
                    // is no `is_covered_reduce`, and it is below a floor, so the live gate denies
                    // it. Its closing half executes and its opening half is refused. A flip whose
                    // WHOLE size clears the floor is one order the venue takes, and falls through.
                    // shortcut: the impact model in `slip` priced the whole order, not the closing
                    // half; upgrade if a run with an impact model reads a non-zero count.
                    (pos.abs(), price, Some((reason, rounded - pos.abs())))
                } else {
                    // Closing/reducing fill must ALWAYS execute. If step-rounding zeroed a small
                    // remainder — reachable because the PIT `step_size` can WIDEN over a position's
                    // life (day-1 open on a fine grid, later close on a coarser one) — fall back to
                    // the raw size so the position is never stranded (also guards the engine's own
                    // force-close paths: stops, liquidation, close-inactive).
                    (if rounded > 0.0 { rounded } else { size }, price, None)
                }
            }
        };
        // Opt-in `StrategyEngineConfig::shortfall_cover`: a fill the account cannot margin is refused WHOLE,
        // a flip's closing half with it, as its reference refuses the order
        // (`OrderBrokerSimulator::shortfall_refuses`).
        let (size, refused) = if size > 0.0 && self.shortfall_refuses(si, side_sign, size, price) {
            let denial = vike_model::RefusalOrderDenial::InsufficientMargin;
            (0.0, Some((RefusalBacktestFill::Denied { denial }, size)))
        } else {
            (size, refused)
        };
        // NOTE (fee-model caveat, see `vike_model::money::commissions`): `is_maker` reaches here decided by ORDER
        // KIND at the dispatch sites, not by crossing aggressiveness — a marketable limit books as
        // a maker fill. Harmless for the flat maker/taker rates used here; it flips the fee SIGN
        // under a rebate-bearing `CommissionSchedule::ProbabilityScaled`.
        //
        // `fee_curve` is `Some` for every schedule shape but the two `StrategyEngine::new` names
        // as flattenable (`PercentMakerTaker`, `Free`) — see `StrategyEngineConfig::commission_schedule`. An
        // unset schedule, and those two, take the frozen `size * price * rate * mult` fold,
        // byte-identical.
        //
        // The fee is booked in the ledger's money: the paper book's own inverse fee (dollars) in
        // coin at the fill price, as `vike_execution::Account` books it; a linear amount is its own.
        // It is priced in the symbol's QUOTE currency, as the paper book and a venue state it, and a
        // converted symbol's is then booked at the rate in force (`commission_rate_of`, the live engine's
        // `fill.commission * rate`): the fill law never sees a rate (decision 0243, item 2). A money amount
        // the run states is the account's money and is booked as stated.
        // A spot (cash) buy is judged at its submit (`Self::cash_buy_refusal`), as the live paper engine judges it.
        let fee = self.fill_commission(si, is_maker, size, price, &mut order);
        FillTerms { size, price, fee, refused, amount_floored, order }
    }

    /// The fee of a fill of `size` at `price` on `symbols[si]`, in the ledger's money: priced by the fill law
    /// with no rate, then booked ([`Self::booked_fee`]). `order` is the order's fees so far, moved past it. The
    /// fill's own ([`Self::fill_terms`]) and a spot buy's at its submit (`Self::cash_buy_refusal`, a taker's on a
    /// fresh order) are priced here.
    ///
    /// `inline(always)`: the fee in `fill_terms`' frame once a fill, as before the split; `#[inline]` F0 xv-sim
    /// idle +0.04/step.
    #[inline(always)]
    pub(super) fn fill_commission(
        &self,
        si: usize,
        is_maker: bool,
        size: f64,
        price: f64,
        order: &mut OrderCommissions,
    ) -> f64 {
        let value = self.quote_value_of_index(si);
        // The symbol's own schedule when the run lists one (`StrategyEngineConfig::fee_schedules`), charged
        // exactly; else the run-wide path, unchanged.
        let schedule = self.fee_by_si.get(si).copied().flatten().or(self.fee_curve);
        // An option whose underlying the run lists is charged on it (`StrategyEngineConfig::commission_underlyings`),
        // at the underlying's mark: the previous step's close on the bar lane, never this one's. On a
        // linear contract only (`vike_fills::broker_sim::commission_on_underlying`): an inverse one is
        // charged as any other fill.
        let underlying = self
            .fee_underlying_by_si
            .get(si)
            .copied()
            .flatten()
            .map(|u| self.symbol[u].price)
            .filter(|u| *u > 0.0);
        let (maker, taker) = (self.maker_commission, self.taker_commission);
        let quoted =
            commission(schedule, maker, taker, is_maker, size, price, value, underlying, order);
        Self::booked_fee(value, quoted, price, self.commission_rate_of(si))
    }

    /// A fee `quoted` by the fill law (the symbol's `value`, filled at `price`) as the ledger books it: the
    /// paper book's own inverse fee (dollars) in coin at the price, as `vike_execution::Account` books it, a
    /// linear amount as it is, and a converted symbol's then at `rate`: the rate in force for a fee priced in
    /// the quote currency, `None` for a symbol the run does not convert and for a commission the run states
    /// as a money amount of the account's currency (`commission_rate_of`), booked as stated. An order fill's
    /// fee and a delivery fee are both booked here.
    fn booked_fee(
        value: ContractValue,
        quoted: f64,
        price: f64,
        rate: Option<vike_model::AccountPerQuote>,
    ) -> f64 {
        let fee = value.in_settle(quoted, price);
        match rate {
            Some(rate) => rate.to_account(fee),
            None => fee,
        }
    }

    /// The DELIVERY fee an expiry settlement of `qty` of `symbols[si]` at `payout` pays
    /// ([`StrategyEngineConfig::delivery_fees`]), a share of its underlying at `underlying`: on a linear
    /// contract, as an option's trading fee ([`Self::fill_terms`]); `0.0` for a symbol not listed and on an
    /// inverse contract.
    fn delivery_fee(&self, si: usize, qty: f64, payout: f64, underlying: f64) -> f64 {
        let Some(schedule) = self.delivery_fee_by_si.get(si).copied().flatten() else {
            return 0.0;
        };
        let value = self.quote_value_of_index(si);
        commission_on_underlying(schedule, qty, payout, underlying, value)
            .map_or(0.0, |quoted| Self::booked_fee(value, quoted, payout, self.quote_rate_of(si)))
    }

    /// The post-cost fold shared by [`Self::apply_fill`] (which computes slippage / PIT-grid /
    /// fee first) and [`Self::settle_at_payout`] (no slippage, no grid, fee `0.0` but an option's
    /// delivery fee — a venue settlement, not an order fill): cash moves, the `TradeFold` cost-basis step,
    /// stop bookkeeping, and the trade + mirror records (a trade's excursions after the run,
    /// [`Self::measure_excursions`]). Extracted VERBATIM from
    /// `apply_fill` — the f64 op order is byte-identical, so every parity gate is unaffected. An
    /// option's exercise books through it too (`OrderBrokerSimulator::exercise`), as a settlement.
    /// A run that logs its ledger or holds a lot ([`Self::fold_more`]) folds the same body out of line.
    pub(super) fn fold_fill(
        &mut self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        ts: i64,
        is_maker: bool,
        fee: f64,
        settlement: bool,
    ) -> Fill {
        if self.fold_more {
            return self.fold_fill_more(si, side_sign, size, price, ts, is_maker, fee, settlement);
        }
        self.fold_fill_as::<false>(si, side_sign, size, price, ts, is_maker, fee, settlement)
    }

    /// [`Self::fold_fill`] in a run that logs its ledger or holds a lot.
    #[cold]
    #[inline(never)]
    fn fold_fill_more(
        &mut self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        ts: i64,
        is_maker: bool,
        fee: f64,
        settlement: bool,
    ) -> Fill {
        self.fold_fill_as::<true>(si, side_sign, size, price, ts, is_maker, fee, settlement)
    }

    /// The one body of [`Self::fold_fill`]. `MORE` ([`Self::fold_more`]): the fill is logged ([`Self::log_ledger`]), and
    /// in a run holding a lot the fold puts the position on the symbol's ([`Self::held_lot`]) as the live account's is
    /// (`Engine::fold_fill`). A compile-time word, not a flag: a run with neither folds `fold_fill_as::<false>`, the fold
    /// as it was with no log to test (each instance has its one caller).
    #[inline]
    fn fold_fill_as<const MORE: bool>(
        &mut self,
        si: usize,
        side_sign: i32,
        size: f64,
        price: f64,
        ts: i64,
        is_maker: bool,
        fee: f64,
        settlement: bool,
    ) -> Fill {
        let value = self.value_of_index(si);
        let delta = side_sign as f64 * size;
        // The REALISED mix and the realised total, recorded beside the charge itself (see
        // `maker_fills`). Two `u64` increments and one add on the fill path, after every gate has
        // already passed — this is the backtest engine, not the live fold the latency gate
        // measures. Settlements are excluded from the counts: they are venue events, and a
        // `settlement` folded into the taker count would describe a fill nobody placed. Their fee
        // (zero, or an option's delivery fee) is still a fee paid.
        if !settlement {
            if is_maker {
                self.maker_fills += 1;
            } else {
                self.taker_fills += 1;
            }
        }
        self.commissions_paid += fee;
        // the equity law's terms (`Self::equity_now`), booked as the live core's `Account::apply_fill` books them
        self.balance -= fee;
        if !self.booked[si] {
            self.booked[si] = true;
            self.book.push(si);
        }
        self.cash = fill_cash(self.cash, value, delta, price, fee);
        if MORE {
            self.log_ledger(si, LedgerEventKind::Fill { side: side_sign as i8, size, price, fee });
        }
        // the lot the gate holds the symbol to, the position put on it as the live account's is (`Engine::fold_fill`)
        let lot = if MORE && self.lot_held { self.held_lot(si) } else { None };
        let st = &mut self.symbol[si];
        // Drive the shared trade fold over this symbol's position state (copy in, fold, write
        // back). The protective-`stop` bookkeeping stays engine-local — the fold owns only the
        // cost-basis/fee-apportionment math; a trade's excursions are measured after the run
        // (`Self::measure_excursions`).
        let mut fold = TradeFold {
            size: st.pos.size,
            average_price: st.pos.average_price,
            entry_commission: st.entry_commission,
            entry_timestamp: st.entry_timestamp,
        };
        let step = match lot {
            None => fold.apply_value(side_sign, size, price, fee, ts, value),
            Some(lot) => {
                let (step, moved) =
                    fold.apply_value_on_lot(side_sign, size, price, fee, ts, value, lot);
                // a lot that moved the size goes before the fill, so the log's rebuild folds the fill on it
                if moved {
                    Self::log_lot_before_fill(&mut self.ledger_events, self.step as u32, si, lot);
                }
                step
            }
        };
        st.pos.size = fold.size;
        st.pos.average_price = fold.average_price;
        st.entry_commission = fold.entry_commission;
        st.entry_timestamp = fold.entry_timestamp;
        // The bar the fill is stamped in, which a fill booked after its bar's step (a close) keeps
        // (`Self::fill_bar`: a tick run's, the last bar closed by the fill). A series with no bar (a tick run before its
        // first close, or with none) books bar 0 here, with no call: out of line, `fill_bar` cost such a fill +10 instr
        // (`tick-sim 1000000 100`, F0 2026-12-02).
        let bar = if self.bars[si].is_empty() { 0 } else { self.fill_bar(si, ts) };
        let st = &mut self.symbol[si];
        match step.kind {
            // where the position's trades' excursion windows start (`Self::measure_excursions`)
            FillKind::Open => st.open_bar = bar,
            FillKind::Add => {}
            _ => {
                // reduce / close / flip
                let c = step.closed.expect("reduce/close/flip yields a closed trade");
                st.realized += c.pnl;
                self.realized_pnl += c.pnl;
                // NB: `c.is_long` is the PRIOR sign — the closed portion's direction (the fold
                // captured it before updating `size`), the side its excursions are measured on.
                st.closed.push((self.trades.len(), st.open_bar, bar));
                match step.kind {
                    // the old stop belonged to the closed position; a flip's new one opens in this bar
                    FillKind::Flip => {
                        st.stop = None;
                        st.open_bar = bar;
                    }
                    FillKind::Close => st.stop = None,
                    _ => {} // Reduce: keep the stop
                }
                self.trades.push(Trade {
                    entry_price: c.entry_price,
                    exit_price: c.exit_price,
                    size: c.size,
                    pnl: c.pnl,
                    commissions: c.commissions,
                    entry_timestamp: c.entry_timestamp,
                    exit_timestamp: c.exit_timestamp,
                    symbol: self.symbols[si].clone(),
                    mae: 0.0,
                    mfe: 0.0,
                    is_long: c.is_long,
                });
            }
        }
        let fill = Fill {
            side: side_sign,
            size,
            price,
            commission: fee,
            timestamp: ts,
            is_maker,
            symbol: self.symbol_key(si),
            mode: self.fill_mode,
            // a fill lane that fills an order placed through the seam stamps its ids (`Self::stamp_fill`)
            order_strategy_id: None,
            rebalance_strategy_id: None,
        };
        if let Some(sink) = &mut self.mirror_fills {
            sink.push(fill.clone());
        }
        self.closed_trades.apply(&fill, "", bar, value, 1.0);
        fill
    }

    /// Every closed trade's MAE and MFE by the shared excursion law, `vike_analytics::excursions::mae_mfe`'s:
    /// non-negative fractions of its entry, over its symbol's bars from its entry to its exit, both included, on the
    /// side it held (`Trade::is_long`). Asked ONCE a run, after it, with each slot's
    /// whole series in `bars` (`StrategyEngine::run` and `run_ticks`); no step tracks an extreme. Each window is cut
    /// here (`vike_analytics::excursions::mae_mfe_window`), from the bars its position opened and its closing fill was
    /// booked in (`OrderBrokerSimulatorSymbolState::closed`), each a step or two from its edge; a run with no bar (a
    /// tick tape alone) cuts none, and every trade keeps its `0.0`, the law's answer for an empty window. Out of line,
    /// so the run loops' functions stay as they were.
    #[inline(never)]
    pub(crate) fn measure_excursions(&mut self) {
        for (st, series) in self.symbol.iter().zip(&self.bars) {
            let bars = &series[..];
            if bars.is_empty() {
                // every window empty: each trade keeps the `0.0` it was booked at, the law's answer for none
                continue;
            }
            for &(at, opened, booked) in &st.closed {
                let t = &mut self.trades[at];
                // a slot's series is in time order, so short walks from the two bars find the window's exact edges
                let mut from = opened.min(bars.len());
                while from < bars.len() && bars[from].timestamp < t.entry_timestamp {
                    from += 1;
                }
                while from > 0 && bars[from - 1].timestamp >= t.entry_timestamp {
                    from -= 1;
                }
                let mut to = (booked + 1).clamp(from, bars.len());
                while to < bars.len() && bars[to].timestamp <= t.exit_timestamp {
                    to += 1;
                }
                while to > from && bars[to - 1].timestamp > t.exit_timestamp {
                    to -= 1;
                }
                let direction = if t.is_long { 1 } else { -1 };
                (t.mae, t.mfe) =
                    vike_analytics::excursions::mae_mfe_window(t, &bars[from..to], Some(direction));
            }
        }
    }

    /// Binary-resolution settlement (pm-economics lane): close the WHOLE open position at the
    /// terminal `payout` price. Fee-free, slippage-free and PIT-grid-free — a settlement is a
    /// venue event, not an order fill, so none of the order-fill costs/gates apply (and a closing
    /// fill must never be gated anyway — the anti-stranding rule). The one charge is an option
    /// EXPIRY's delivery fee: with `underlying` (the mark its intrinsic was read against) an option
    /// [`StrategyEngineConfig::delivery_fees`] lists pays [`Self::delivery_fee`]. Records a distinct
    /// [`SettlementFill`] in [`Self::settlements`] and returns the close `Fill` (fee `0.0`, or that
    /// delivery fee) for `on_fill`; `None` when already flat. The caller (the engine's resolution sweep) latches the
    /// symbol resolved and cancels its resting orders BEFORE calling this, so the `on_fill` this
    /// fill triggers cannot re-open the market. When the ledger mirror is enabled the settlement's
    /// `Fill` reaches [`Self::mirror_fills`] too, right after its [`SettlementFill`] in
    /// [`Self::settlements`], which is how a consumer tells the payout from a trade.
    pub(crate) fn settle_at_payout(
        &mut self,
        si: usize,
        payout: f64,
        ts: i64,
        underlying: Option<f64>,
    ) -> Option<Fill> {
        let pos = self.symbol[si].pos.size;
        if pos == 0.0 {
            return None;
        }
        let side = vike_model::closing_side(pos);
        let qty = pos.abs();
        let fee = underlying.map_or(0.0, |u| self.delivery_fee(si, qty, payout, u));
        self.settlements.push(SettlementFill {
            symbol: self.symbols[si].clone(),
            payout,
            qty,
            side,
            timestamp: ts,
        });
        Some(self.fold_fill(si, side, qty, payout, ts, false, fee, true))
    }

    /// Variation-margin settlement sweep for one step (the opt-in
    /// [`StrategyEngineConfig::settlement_period_ms`] cadence — see that field for the full contract).
    ///
    /// Returns IMMEDIATELY when the cadence is unset or non-positive, which is what keeps every
    /// default run byte-identical: no bucket is ever computed, no symbol is ever visited. When the
    /// step's bucket (`ts.div_euclid(period)`) still matches the stored one this is also a no-op;
    /// on the first step of a run the bucket is merely ANCHORED (there is no prior mark to settle
    /// against).
    ///
    /// On a boundary, for each symbol with an open position: `dpl = size * (price - average_price) *
    /// mult` is added to `realized`, to the ledger's `realized_pnl` and to `settled_profit`, `average_price` is
    /// reset to `price`, and a `LedgerEventKind::Variation` is logged so the equity log's rebuild moves the same two
    /// terms. `equity_now()` and the per-symbol curve `realized + size·(price − average_price)·mult` each see their
    /// realized term move by `+dpl` and their unrealized one by `−dpl`. Symbols are visited in `symbols` order (the engine's deterministic
    /// insertion order), so the sequence of settlements is reproducible; no cross-symbol f64 sum is
    /// formed here, so there is no `compensated_sum` site to preserve.
    pub(crate) fn settle_variation_margin(&mut self, ts: i64) {
        let period = match self.settlement_period_ms {
            Some(p) if p > 0 => p,
            _ => return,
        };
        let bucket = ts.div_euclid(period);
        match self.settle_bucket {
            Some(b) if b == bucket => return,
            Some(_) => self.settle_bucket = Some(bucket),
            None => {
                // first step: anchor only — nothing has been marked yet
                self.settle_bucket = Some(bucket);
                return;
            }
        }
        for si in 0..self.symbols.len() {
            let value = self.value_of_index(si);
            let st = &self.symbol[si];
            if st.pos.size == 0.0 {
                continue;
            }
            let mark = st.price;
            // `size * (mark - average_price) * mult` on a linear symbol; the coin PnL on an inverse one,
            // whose cash leg is as additive across marks, so equity is unchanged here either way.
            let dpl = super::lookups::settle_unrealized_pnl(value, &st.pos, mark);
            if dpl == 0.0 {
                continue; // flat mark: nothing crosses, and the basis is already `mark`
            }
            let st = &mut self.symbol[si];
            st.pos.average_price = mark;
            st.realized += dpl;
            st.settled_profit += dpl;
            let settled_profit = st.settled_profit;
            self.realized_pnl += dpl;
            self.log_ledger(si, LedgerEventKind::Variation { mark });
            self.variation_settlements.push(SettlementVariation {
                symbol: self.symbols[si].clone(),
                timestamp: ts,
                mark,
                amount: dpl,
                settled_profit,
            });
        }
    }
}
