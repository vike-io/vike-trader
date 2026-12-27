//! vike-backtest-vectorized — the ONE vectorized backtest kernel: a HISTORY-only run of target weights
//! over a time×symbol matrix of bars.
//!
//! What it is: market orders by target (`weights[t, s]`), each filled at the NEXT bar's open, charged
//! the commission, the slippage and the funding. What it is NOT: no intrabar stop, no bracket, no cash
//! gate and no liquidation (the event engine, `vike-simulator`'s `StrategyEngine`, has those), and it is
//! not the live path: nothing here reaches an order book, a venue or the live core. It names only crates
//! below it (`vike-model`, `vike-marketdata`, `vike-math`, `vike-analytics`, `vike-fills`, `vike-execution`
//! for the one equity law) and none of the simulator's code; it was `vike-simulator`'s `vector_engine`
//! module until 2026-12-23, moved unchanged. [`Matrix`], [`VectorBacktestEngine`] and [`fast_portfolio_backtest`] are its vocabulary.
//!
//! The multi-asset (time×symbol) portfolio kernel — the vectorized fast path for
//! cross-sectional / target-weight strategies. Exact port of
//! `core/portfolio_fastsim.py::_portfolio_kernel` / `fast_portfolio_backtest`.
//!
//! SCOPE (the parity boundary — deliberately narrow): the `cash_gate=False` market-order
//! target-weight path ONLY — next-open fills, COLUMN-order application on one account (its cash
//! may go negative; no gate, no reduce-first, no weight priority), taker fees, slippage, funding,
//! cost-basis averaging. Out of scope (use the event engine): stops/brackets, cash gate,
//! volume/position caps, leverage capping, membership masks, liquidation, sub-bars, sizers.
//!
//! **The equity is the one law** (`vike_execution::delta_equity`, the event engine's and the live core's): the
//! starting cash, plus the balance (every fee out and funding in, in event order), plus the realized PnL (in fill
//! order), plus each traded symbol's unrealized PnL summed by `compensated_sum` in first-fill order. So
//! `engine_kernel_parity` holds the two engines to the bit with several legs held at once.
//!
//! **The costs are the event engine's, through the same vike-fills calls** (the owner's word of 2026-11-19:
//! one cost type, `vike_model::Costs`, which [`VectorBacktestEngine::run`] takes): a fee schedule
//! through `vike_fills::broker_sim::commission` (the flat taker rate without one), the slippage fraction
//! plus the market-impact model's (`vike_fills::market_impact`'s `measure_series` over the `window` bars that
//! closed before the fill bar, as `window_stats_before` reads them), then the fixed price amount
//! (`adverse_fill_amount`). Linear contracts only, no underlying (an option's fee on its underlying stays the
//! event engine's). With none of them set every fill is the frozen r3 arithmetic, bit for bit. A research study
//! runs its decisions through it over stored bars ([`VectorBacktestEngine::run_over_bars`]), charged the recipe's
//! `Costs`, so a study pays what a backtest pays. With no commission stated, each leg pays its venue table's
//! schedule for its KEPT row ([`VectorBacktestEngine::run_over_bars_with_commissions`], the one law
//! `vike_fills::costs::commission_schedule_of`), as the event engine charges each symbol its `fee_schedules` entry.
//!
//! THE TARGET-WEIGHTS CONTRACT: `weights[t, s]` is the weight DECIDED at bar `t` (closes ≤ t),
//! realized at `t+1`'s open; NaN = "no rebalance decided" (queue nothing); weight 0.0 for a
//! held symbol drives a full close; the last bar's row is never acted on.
//!
//! **Maker/taker law (fee model follow-up 3):** every fill this kernel produces is a REBALANCE
//! crossing the market at the next bar's open (§1 above) — there is no resting-limit path here, so
//! `is_maker` is always `false` and every fill is charged `taker_commission`. That agrees with the event
//! engine's own classification (`is_maker := kind == Limit`) for the SAME strategy verb this kernel
//! mirrors (`OrderBrokerSimulator::strategy_order_target_percent`, which only ever submits `OrderKind::Market`
//! rebalances) — the two engines are reconciliation partners precisely because neither one has a
//! maker-classified fill on this path. `maker_commission` is threaded through the public API anyway — DEAD
//! at every call site today — so a future maker-classified fill path here cannot silently default
//! to `taker_commission` by omission; it must consciously wire this parameter in. `engine_kernel_parity`'s
//! fee-schedule-armed row proves the two engines agree bit-for-bit under a schedule with maker !=
//! taker precisely BECAUSE this kernel never reads its maker side.
//!
//! # Currency conversion (decision 0243): [`VectorBacktestEngine::run_with_conversions`]
//!
//! A column QUOTED in another currency than the account's (EURJPY on a dollar account) is booked through the
//! conversion series that names it (`vike_execution::ConversionSeries::symbols`), by the series' own rate law
//! (`crates/vike-execution/src/account/fx/series.rs`'s module doc) and the event engine's booking
//! (`crates/vike-simulator/src/engine/sim_broker/conversion.rs`'s module doc), which this kernel restates and
//! `engine_kernel_parity` holds to the bit:
//!
//! * **The rate of bar `t`** is the close of the pair's last bar that had CLOSED by `ts[t]`, the bar's open
//!   (`ConversionSeries::rate_of_closed`), put in force ONCE per bar per pair, before anything of the bar books,
//!   and written into the column's contract value (`vike_model::ContractValue::in_account`). Every number of bar
//!   `t` is at that one rate: the realized PnL of a fill (so a close books at the rate of the bar it FILLS on,
//!   never an entry rate), the funding, the unrealized PnL at the bar's close and the weight's quantity
//!   (`ContractValue::units_worth` on that value). The rate is never asked at a later moment.
//! * **The rate enters where money is booked, never in the fill law**: `vike-fills` prices the fill and its
//!   commission with no rate. A commission priced on the fill's VALUE (a percent, a stated schedule no unit
//!   names) is in the column's own quote currency and is booked times the rate of its fill bar
//!   (`vike_model::AccountPerQuote::to_account`). A MONEY AMOUNT the run states (`per_order`, `per_contract`:
//!   `vike_model::Commission::is_in_account_currency`) is the account's money already: the fill law's number
//!   is booked as stated and no rate touches it, as in the event engine.
//! * **A stale or absent rate denies an opening** (`ConversionSeries::stale_at`, the one staleness law the core's
//!   account and the event engine judge by, asked at the CLOSE of the bar that decides, `ts[t]` plus the run's bar
//!   length `bar_ms`: the live core's clock, which the event engine's bar step judges by too, decision 0271; `bar_ms`
//!   0 asks at the open; no rate before the pair's first close): the delta is queued only when the position covers
//!   it (`vike_model::is_covered_reduce`, the gate's own exemption), so a close and a partial reduce always fill
//!   and a flip is denied WHOLE. A denied delta is a `vike_model::OrderDrop` carrying
//!   `RefusalOrderDenial::QuoteRateStale` in the record's `TradingRecordSimulator::dropped`, the time it was judged
//!   at in `dropped_at`. Valuation keeps the last rate; a delta decided at `t` books at `t+1`'s rate whatever its age.
//!   A one-to-one rate of a `ConversionSeries::par_where_missing` series is never stale.
//! * **No text in the loop**: each column is matched to its series once, by name, before the first bar.
//!
//! A run with no conversion is the same loop's OTHER instance (`portfolio_kernel::<false>`), which reads no
//! rate: [`fast_portfolio_backtest`], [`VectorBacktestEngine::run`] and `run_with_conversions` with an empty
//! list are the frozen arithmetic, bit for bit.
//!
//! ⚠ **Only `run_with_conversions` converts.** [`VectorBacktestEngine::run`] and
//! [`VectorBacktestEngine::run_over_bars`] know no currency: a research study that hands them symbols of two
//! quote currencies (USDJPY beside EURUSD) gets yen and dollars summed in ONE number, and nothing says so.

use vike_execution::ConversionSeries;
use vike_marketdata::interval::bar_close;
use vike_marketdata::{Bar, Symbol};
use vike_math::summation::CompensatedSum;
use vike_model::{
    CommissionSchedule, Costs, OrderCommissions, OrderDrop, QuoteRate, RefusalOrderDenial, Trade,
    TradeFold, is_covered_reduce,
};

use vike_analytics::{TradingRecord, TradingRecordSimulator, TradingRecordSource};
use vike_fills::broker_sim::{adverse_fill_amount, adverse_fill_price, commission};
use vike_fills::market_impact::{
    ImpactCharge, ImpactLane, ProfileEngineSlippageTerms, fill_slippage, measure_series,
};

/// The refusals this crate words for a person, each with its catalog id.
pub mod refusals;

use refusals::RefusalBacktestVectorized;

const DEAD_BAND: f64 = 1e-12; // |delta shares| <= this -> skip (mirrors Strategy._engine_target)

/// A row-major (T, S) matrix of f64.
#[derive(Debug, Clone)]
pub struct Matrix {
    pub data: Vec<f64>,
    pub t: usize,
    pub s: usize,
}

impl Matrix {
    pub fn new(data: Vec<f64>, t: usize, s: usize) -> Self {
        assert_eq!(data.len(), t * s, "matrix shape mismatch");
        Matrix { data, t, s }
    }
    #[inline]
    pub fn at(&self, t: usize, s: usize) -> f64 {
        self.data[t * self.s + s]
    }
}

// Kernel output is the shared `TradingRecord` (see `vike_analytics::record`).

/// One-pass time×symbol simulation mirroring `MultiSymbolEngine.run` (cash_gate=False).
/// Per bar t: (1) fill deltas queued at t-1 at `opens[t,s]` in COLUMN order on shared cash;
/// (2) funding on held positions (marked at close); (3) the equity once, by the one law (shared snapshot);
/// (4) decide next deltas `w·eq/(close·multiplier) − pos` (dead-band 1e-12) — skipped on the last
/// bar, and held on a close that is no usable price.
///
/// The costs are the event engine's resolved fields (`StrategyEngineConfig`'s `commission_rate`/`commission_schedule`,
/// and `slippage`/`slippage_amount`/`impact` as `slippage`): a schedule overrides the flat rates, as there.
/// `volumes` is what the impact model measures its window's mean against; it is read only with a model.
///
/// This is the loop's PLAIN instance (`portfolio_kernel::<false>`): no conversion, no rate read, each column's
/// money in its own quote unit and all of them in one pool.
#[expect(clippy::too_many_arguments)]
pub fn fast_portfolio_backtest(
    opens: &Matrix,
    closes: &Matrix,
    volumes: &Matrix,
    funding: &Matrix,
    ts: &[i64],
    target_weights: &Matrix,
    // Threaded through but DEAD — see the module doc "Maker/taker law": this kernel never
    // produces a maker-classified fill, so `maker_commission` exists only to stop a future maker path
    // from silently reusing `taker_commission`.
    maker_commission: f64,
    taker_commission: f64,
    commission_schedule: Option<CommissionSchedule>,
    slippage: &ProfileEngineSlippageTerms,
    init_cash: f64,
    multiplier: f64,
    symbols: Option<&[String]>,
    build_trades: bool,
) -> TradingRecord {
    portfolio_kernel::<false>(
        opens,
        closes,
        volumes,
        funding,
        ts,
        target_weights,
        maker_commission,
        taker_commission,
        commission_schedule,
        slippage,
        init_cash,
        multiplier,
        symbols,
        build_trades,
        &[],
        0,
        false,
        &[],
    )
}

/// The ONE loop body [`fast_portfolio_backtest`] (`CONVERTING` false) and
/// [`VectorBacktestEngine::run_with_conversions`] (`CONVERTING` true) share, an instance each (the pattern of
/// `vike_model::TradeFold`'s `fold_value::<const ON_LOT: bool>`), so the run with no conversion is the run as
/// it was: its instance reads no rate, holds no conversion state (every vector below is empty) and keeps the
/// frozen arithmetic. The converting instance books each column `conversions` names by the module doc's
/// "Currency conversion"; `symbols` is then one name a column, and `commission_in_account_currency` says the
/// run's commission is a money amount of the account's currency, booked as stated
/// (`vike_model::Commission::is_in_account_currency`; the plain instance never reads it).
///
/// `commission_schedules` is each column's schedule, one a column, already resolved by the one law
/// ([`commission_schedules_of`]); EMPTY charges every column at `commission_schedule`, as before.
#[expect(clippy::too_many_arguments)]
// index loops (not iterators) are deliberate: they mirror the Python kernel's `for s in
// range(S)` across six parallel state arrays, keeping the parity mapping line-for-line.
#[expect(clippy::needless_range_loop)]
fn portfolio_kernel<const CONVERTING: bool>(
    opens: &Matrix,
    closes: &Matrix,
    volumes: &Matrix,
    funding: &Matrix,
    ts: &[i64],
    target_weights: &Matrix,
    maker_commission: f64,
    taker_commission: f64,
    commission_schedule: Option<CommissionSchedule>,
    slippage: &ProfileEngineSlippageTerms,
    init_cash: f64,
    multiplier: f64,
    symbols: Option<&[String]>,
    build_trades: bool,
    conversions: &[ConversionSeries],
    bar_ms: i64,
    commission_in_account_currency: bool,
    commission_schedules: &[Option<CommissionSchedule>],
) -> TradingRecord {
    let t_len = closes.t;
    let s_len = closes.s;
    assert!(commission_schedules.is_empty() || commission_schedules.len() == s_len);
    assert_eq!(opens.t, t_len);
    assert_eq!(volumes.t, t_len);
    assert_eq!(funding.t, t_len);
    assert_eq!(target_weights.t, t_len);
    assert_eq!(ts.len(), t_len);

    let mut equity = vec![0.0_f64; t_len];
    let mut pos = vec![0.0_f64; s_len];
    let mut avg = vec![0.0_f64; s_len];
    let mut entry_commission = vec![0.0_f64; s_len];
    let mut entry_ts = vec![0_i64; s_len];
    let mut queued_side = vec![0_i32; s_len];
    let mut queued_quantity = vec![0.0_f64; s_len];
    let mut trades: Vec<Trade> = Vec::new();
    let mut nt = 0_usize;
    // The one equity law's terms (`vike_execution::delta_equity`), booked as the event engine books them.
    let (mut balance, mut realized) = (0.0_f64, 0.0_f64);
    let (mut book, mut booked) = (Vec::with_capacity(s_len), vec![false; s_len]);
    let mut funding_paid = 0.0_f64; // NET funding cashflow (Σ -funding); surfaced on the result
    // Fills a configured impact model could not price (a window too short to measure): the
    // event engine's `OrderBrokerSimulator::impact_unpriced`, charged the flat fraction alone.
    let mut impact_unpriced = 0_u64;
    // The kernel's one contract: linear at the bare multiplier, so every product is the one it booked.
    let value = vike_model::ContractValue::linear(multiplier);
    // The converting instance's state. Each column's series, matched by NAME once, here: the loop compares no
    // text. Per series, the event engine's booking cursor: the pair's bars closed so far, the rate in force
    // and whether it is the one-to-one answer. Per column, its value at that rate (the bare one until a rate).
    let series_of: Vec<Option<usize>> = match symbols {
        Some(names) if CONVERTING => names
            .iter()
            .map(|name| conversions.iter().position(|c| c.symbols.contains(name)))
            .collect(),
        _ => Vec::new(),
    };
    let mut closed = vec![0_usize; conversions.len()];
    let mut rate: Vec<Option<QuoteRate>> =
        conversions.iter().map(|c| c.rate_of_closed(0, i64::MIN)).collect();
    let mut par: Vec<bool> = conversions.iter().map(|c| c.par_where_missing).collect();
    let mut in_account = vec![value; series_of.len()];
    // Deltas a stale or absent rate denied, and the time of the bar that decided each.
    let (mut dropped, mut dropped_at) = (Vec::new(), Vec::new());

    for t in 0..t_len {
        // 0) Converting: put in force the close of each pair's last bar closed by this bar's open, once per
        // bar of the pair and before anything of the bar books, and write its columns' value at it.
        if CONVERTING {
            for (k, series) in conversions.iter().enumerate() {
                let before = closed[k];
                while series
                    .bars
                    .get(closed[k])
                    .is_some_and(|b| b.closed_at(series.interval_ms, ts[t]))
                {
                    closed[k] += 1;
                }
                // A one-to-one series is asked at every bar: a bar that should have closed by now and did
                // not turns its rate to one with no new close.
                if closed[k] == before && !series.par_where_missing {
                    continue;
                }
                // A close that is no rate, or a product past f64's range: the last value stands, never par.
                let Some(now) = series.rate_of_closed(closed[k], ts[t]) else { continue };
                let Some(at_rate) = value.in_account(now.account_per_quote.get()) else { continue };
                rate[k] = Some(now);
                par[k] = series.par_at(ts[t]);
                for s in 0..s_len {
                    if series_of[s] == Some(k) {
                        in_account[s] = at_rate;
                    }
                }
            }
        }
        // A column's value for this bar: in the account's currency at the rate in force, or the bare one.
        let value_of = |s: usize| if CONVERTING { in_account[s] } else { value };

        // 1) Fill deltas queued at t-1 at THIS bar's open, in column order, on shared cash.
        for s in 0..s_len {
            if queued_quantity[s] <= 0.0 {
                continue;
            }
            let side = queued_side[s];
            let qty = queued_quantity[s];
            let raw_open = opens.at(t, s);
            // `OrderBrokerSimulator::slippage_for` on the bar lane: no model is the fraction itself (no
            // arithmetic, r3's bits); a model adds the ONE law's estimate (`fill_slippage`: a taker, linear, no
            // limit) over the bars closed before this one.
            let slip = match &slippage.impact {
                None => slippage.fraction,
                Some((model, window)) => {
                    let fill = ImpactCharge {
                        lane: ImpactLane::Bar,
                        is_maker: false,
                        side,
                        size: qty,
                        price: raw_open,
                        coin: None,
                        limit: None,
                    };
                    let stats = || {
                        let lo = t.saturating_sub(*window);
                        let prices = (lo..t).map(|i| closes.at(i, s));
                        let sizes = (lo..t).map(|i| volumes.at(i, s));
                        measure_series(prices, sizes, t - lo)
                    };
                    let (slip, unpriced) = fill_slippage(slippage.fraction, &**model, &fill, stats);
                    impact_unpriced += u64::from(unpriced);
                    slip
                }
            };
            let fill_price = adverse_fill_price(raw_open, side, slip);
            let (fill_price, _) = adverse_fill_amount(fill_price, side, slippage.amount, false);
            // The column's own schedule where the run resolved one a column, else the run's: one compare a fill.
            let fee = commission(
                commission_schedules.get(s).copied().unwrap_or(commission_schedule),
                maker_commission,
                taker_commission,
                false,
                qty,
                fill_price,
                value,
                None,
                &mut OrderCommissions::default(),
            );
            // Converting: the fee was priced in the column's quote currency (the bare `value`: the fill law
            // knows no ledger) and is booked at the rate in force; a money amount the run states is the
            // account's money already and is booked as stated.
            let fee = if CONVERTING
                && !commission_in_account_currency
                && let Some(r) = series_of[s].and_then(|k| rate[k].as_ref())
            {
                r.account_per_quote.to_account(fee)
            } else {
                fee
            };
            balance -= fee;
            if !booked[s] {
                booked[s] = true;
                book.push(s);
            }

            // Drive the shared trade fold over this symbol's SoA state slot (copy in, fold, write
            // back) — one implementation shared with the event engine and the report.
            let mut fold = TradeFold {
                size: pos[s],
                average_price: avg[s],
                entry_commission: entry_commission[s],
                entry_timestamp: entry_ts[s],
            };
            // `TradeFold::apply` is this call at the bare value, bit for bit.
            let step = fold.apply_value(side, qty, fill_price, fee, ts[t], value_of(s));
            pos[s] = fold.size;
            avg[s] = fold.average_price;
            entry_commission[s] = fold.entry_commission;
            entry_ts[s] = fold.entry_timestamp;
            if let Some(c) = step.closed {
                // reduce / close / flip -> a closed-portion Trade
                realized += c.pnl;
                nt += 1;
                if build_trades {
                    trades.push(Trade {
                        entry_price: c.entry_price,
                        exit_price: c.exit_price,
                        size: c.size,
                        pnl: c.pnl,
                        commissions: c.commissions,
                        entry_timestamp: c.entry_timestamp,
                        exit_timestamp: c.exit_timestamp,
                        symbol: symbols.map(|sy| sy[s].clone()).unwrap_or_default(),
                        mae: 0.0,
                        mfe: 0.0,
                        is_long: c.is_long,
                    });
                }
            }
            // consume the queued order
            queued_quantity[s] = 0.0;
            queued_side[s] = 0;
        }

        // 2) Perp funding on held positions (marked at close).
        for s in 0..s_len {
            let f = funding.at(t, s);
            if f != 0.0 && pos[s] != 0.0 {
                let fc = value_of(s).funding(pos[s], closes.at(t, s), f);
                balance -= fc;
                funding_paid -= fc; // twin of the event engine's accrual (Σ MirrorFunding.amount)
            }
        }

        // 3) The equity by the one law (single shared snapshot — curve AND sizing). The sum is
        // `compensated_sum`'s own fold, spelled here so it is inlined: as a call it stayed out of line and its
        // closure held `value_of` by address, which the plain instance paid for on every bar.
        let mut unrealized = CompensatedSum::default();
        for &s in &book {
            unrealized.add(value_of(s).unrealized_pnl(avg[s], closes.at(t, s), pos[s]));
        }
        let eq = vike_execution::delta_equity(init_cash, balance, realized, unrealized.total());
        equity[t] = eq;

        // 4) Decide next-bar deltas from this bar's target weights (skip the last bar).
        if t + 1 < t_len {
            for s in 0..s_len {
                let w = target_weights.at(t, s);
                if w.is_nan() {
                    continue; // NaN -> no rebalance decided for this symbol/bar
                }
                let c = closes.at(t, s);
                // No usable price: hold, the guard of `OrderBrokerSimulator::strategy_order_target_percent`
                // and of live. A NaN close holds too: it decided no delta before this guard.
                if c.is_nan() || c <= 0.0 {
                    continue;
                }
                // The one sizing law. A converted column's rate is in its value already (`in_account`), so
                // the law's own rate argument stays one: the same bits as the bare value sized at the rate.
                let target_shares = value_of(s).units_worth(w * eq, c, 1.0).unwrap_or(0.0);
                let delta = target_shares - pos[s];
                let (side, qty) = if delta > DEAD_BAND {
                    (1, delta)
                } else if delta < -DEAD_BAND {
                    (-1, -delta)
                } else {
                    continue; // |delta| <= dead-band -> no order
                };
                // Converting: on a stale rate, or none yet, only a delta the position covers is queued; an
                // opening (a flip whole) is dropped in the live gate's words, judged and stamped at the deciding bar's
                // CLOSE, the core's clock. A one-to-one rate is never stale.
                let judged = bar_close(ts[t], bar_ms);
                if CONVERTING
                    && series_of[s].is_some_and(|k| {
                        rate[k]
                            .as_ref()
                            .is_none_or(|r| !par[k] && conversions[k].stale_at(r.as_of_ms, judged))
                    })
                    && !is_covered_reduce(side, pos[s], qty)
                {
                    dropped.push(OrderDrop {
                        symbol: symbols.map(|sy| Symbol::new(&sy[s])).unwrap_or_default(),
                        reason: RefusalOrderDenial::QuoteRateStale.error_code().into(),
                        size: qty,
                        weight: w,
                    });
                    dropped_at.push(judged);
                    continue;
                }
                queued_side[s] = side;
                queued_quantity[s] = qty;
            }
        }
    }

    let final_equity = if t_len > 0 { equity[t_len - 1] } else { init_cash };
    TradingRecord {
        source: TradingRecordSource::Backtest(TradingRecordSimulator {
            impact_unpriced,
            dropped,
            dropped_at,
            ..Default::default()
        }),
        trades,
        equity_curve: equity,
        final_equity,
        n_trades: nt,
        funding_paid,
        ..Default::default()
    }
}

/// The one public vectorized backtest kernel — target-weight, any S (S=1 is the single case).
/// Zero-size struct grouping the batch entry point; the free `fast_portfolio_backtest` fn is the
/// implementation detail (and the r3 parity-gate target).
pub struct VectorBacktestEngine;

impl VectorBacktestEngine {
    /// One-pass vectorized backtest over a T×S target-weight matrix, charged `costs` (THE cost type,
    /// resolved as a backtest resolves it for the event engine: `Commission::engine_commission` and
    /// `vike_fills::market_impact::slippage_terms`). See `fast_portfolio_backtest`.
    ///
    /// # Errors
    ///
    /// A slippage table its own check refuses, in its words.
    #[expect(clippy::too_many_arguments)]
    pub fn run(
        opens: &Matrix,
        closes: &Matrix,
        volumes: &Matrix,
        funding: &Matrix,
        ts: &[i64],
        target_weights: &Matrix,
        costs: &Costs,
        init_cash: f64,
        multiplier: f64,
        symbols: Option<&[String]>,
        build_trades: bool,
    ) -> Result<TradingRecord, String> {
        let (commission_rate, commission_schedule) = costs.commission.engine_commission();
        let slippage = vike_fills::market_impact::slippage_terms(costs.slippage.as_ref())?;
        Ok(fast_portfolio_backtest(
            opens,
            closes,
            volumes,
            funding,
            ts,
            target_weights,
            commission_rate,
            commission_rate,
            commission_schedule,
            &slippage,
            init_cash,
            multiplier,
            symbols,
            build_trades,
        ))
    }

    /// [`Self::run`] on an account some columns are NOT quoted in the currency of (decision 0243): each column
    /// a series of `conversions` names (`ConversionSeries::symbols` holds its entry of `symbols`, one name a
    /// column) is booked in the account's currency at the pair's rate, by the module doc's "Currency
    /// conversion"; every other column is booked as [`Self::run`] books it. The series are the ones a backtest
    /// loads and judges for the event engine. `bar_ms` is one bar's length, ms: a rate's age is judged at the
    /// deciding bar's close, `ts` plus it (0: at its open). `kept_row_commissions` is
    /// [`Self::run_over_bars_with_commissions`]'s list, one a column or empty. An empty `conversions` with an empty
    /// list IS [`Self::run`], bit for bit.
    ///
    /// # Errors
    ///
    /// What [`Self::run`] refuses, and a list that is not one a column.
    ///
    /// # Panics
    ///
    /// With a conversion: `symbols` that are not one a column, or a series whose bars are not sorted by time.
    /// A last line of defence, as the event engine's: the loader sorts and judges a series before a run.
    #[expect(clippy::too_many_arguments)]
    pub fn run_with_conversions(
        opens: &Matrix,
        closes: &Matrix,
        volumes: &Matrix,
        funding: &Matrix,
        ts: &[i64],
        target_weights: &Matrix,
        costs: &Costs,
        init_cash: f64,
        multiplier: f64,
        symbols: &[String],
        build_trades: bool,
        conversions: &[ConversionSeries],
        bar_ms: i64,
        kept_row_commissions: &[Option<CommissionSchedule>],
    ) -> Result<TradingRecord, String> {
        if !conversions.is_empty() {
            assert_eq!(
                symbols.len(),
                closes.s,
                "a conversion books a column by its name: one a column"
            );
            assert!(
                conversions.iter().all(|c| c.bars.is_sorted_by_key(|b| b.timestamp)),
                "a conversion series must be sorted by ts"
            );
        }
        Self::run_resolved(
            opens,
            closes,
            volumes,
            funding,
            ts,
            target_weights,
            costs,
            init_cash,
            multiplier,
            Some(symbols),
            build_trades,
            conversions,
            bar_ms,
            kept_row_commissions,
        )
    }

    /// The costs resolved as [`Self::run`] resolves them, each column's schedule by the one law
    /// ([`commission_schedules_of`]), then the kernel's instance: the converting one only with a conversion.
    /// How often: once a run.
    #[expect(clippy::too_many_arguments)]
    fn run_resolved(
        opens: &Matrix,
        closes: &Matrix,
        volumes: &Matrix,
        funding: &Matrix,
        ts: &[i64],
        target_weights: &Matrix,
        costs: &Costs,
        init_cash: f64,
        multiplier: f64,
        symbols: Option<&[String]>,
        build_trades: bool,
        conversions: &[ConversionSeries],
        bar_ms: i64,
        kept_row_commissions: &[Option<CommissionSchedule>],
    ) -> Result<TradingRecord, String> {
        let (commission_rate, commission_schedule) = costs.commission.engine_commission();
        let slippage = vike_fills::market_impact::slippage_terms(costs.slippage.as_ref())?;
        let commission_schedules = commission_schedules_of(costs, kept_row_commissions, closes.s)?;
        let kernel = if conversions.is_empty() {
            portfolio_kernel::<false>
        } else {
            portfolio_kernel::<true>
        };
        Ok(kernel(
            opens,
            closes,
            volumes,
            funding,
            ts,
            target_weights,
            commission_rate,
            commission_rate,
            commission_schedule,
            &slippage,
            init_cash,
            multiplier,
            symbols,
            build_trades,
            conversions,
            bar_ms,
            costs.commission.is_in_account_currency(),
            &commission_schedules,
        ))
    }

    /// [`Self::run`] over `legs`, one series of bars a symbol on ONE timestamp grid, at `target_weights`
    /// (row-major, a row a bar and a column a leg; `NaN` decides nothing), with no funding and no trade list:
    /// how a research study runs its decisions as a backtest runs them, charged `costs`, THE cost type.
    ///
    /// # Errors
    ///
    /// Legs that are not on one timestamp grid, weights of another shape, and what [`Self::run`] refuses.
    pub fn run_over_bars(
        legs: &[&[Bar]],
        target_weights: &[f64],
        costs: &Costs,
        init_cash: f64,
        multiplier: f64,
    ) -> Result<TradingRecord, String> {
        Self::run_over_bars_with_commissions(
            legs,
            target_weights,
            costs,
            &[],
            init_cash,
            multiplier,
        )
    }

    /// [`Self::run_over_bars`] with each leg's venue table schedule for its KEPT row (`kept_row_commissions`, one a
    /// leg, or empty: a study asks its host, `vike_user_research::StudyContext::kept_commission_schedule`). Each leg
    /// pays by the one law (`vike_fills::costs::commission_schedule_of`): the commission `costs` states, an explicit
    /// zero included, for every leg; else the leg's table schedule; else none. An empty list IS
    /// [`Self::run_over_bars`], bit for bit.
    ///
    /// # Errors
    ///
    /// What [`Self::run_over_bars`] refuses, and a list that is not one a leg.
    pub fn run_over_bars_with_commissions(
        legs: &[&[Bar]],
        target_weights: &[f64],
        costs: &Costs,
        kept_row_commissions: &[Option<CommissionSchedule>],
        init_cash: f64,
        multiplier: f64,
    ) -> Result<TradingRecord, String> {
        let ts: Vec<i64> =
            legs.first().map(|leg| leg.iter().map(|b| b.timestamp).collect()).unwrap_or_default();
        let (t_len, s_len) = (ts.len(), legs.len());
        if legs.iter().any(|leg| !leg.iter().map(|b| b.timestamp).eq(ts.iter().copied())) {
            return Err(
                "the legs are not on one timestamp grid: align them to the bars they all have"
                    .into(),
            );
        }
        if target_weights.len() != t_len * s_len {
            return Err(format!(
                "{} target weights for {t_len} bars of {s_len} legs: one a bar and leg",
                target_weights.len()
            ));
        }
        let column = |field: fn(&Bar) -> f64| {
            let values = (0..t_len).flat_map(|t| legs.iter().map(move |leg| field(&leg[t])));
            Matrix::new(values.collect(), t_len, s_len)
        };
        Self::run_resolved(
            &column(|b| b.open),
            &column(|b| b.close),
            &column(|b| b.volume),
            &Matrix::new(vec![0.0; t_len * s_len], t_len, s_len),
            &ts,
            &Matrix::new(target_weights.to_vec(), t_len, s_len),
            costs,
            init_cash,
            multiplier,
            None,
            false,
            &[],
            0,
            kept_row_commissions,
        )
    }
}

/// Each column's schedule by the one law (`vike_fills::costs::commission_schedule_of`): what `costs` states, else the
/// column's entry of `kept_row_commissions`, else none. Empty for an empty list (every column at the run's).
/// How often: once a run, before the first bar; never in the loop.
fn commission_schedules_of(
    costs: &Costs,
    kept_row_commissions: &[Option<CommissionSchedule>],
    columns: usize,
) -> Result<Vec<Option<CommissionSchedule>>, String> {
    if !kept_row_commissions.is_empty() && kept_row_commissions.len() != columns {
        return Err(RefusalBacktestVectorized::KeptRowCommissionsNotOneAColumn {
            given: kept_row_commissions.len(),
            columns,
        }
        .to_string());
    }
    Ok(kept_row_commissions
        .iter()
        .map(|&kept| vike_fills::costs::commission_schedule_of(Some(costs), kept))
        .collect())
}
