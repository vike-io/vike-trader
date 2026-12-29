//! **The record of a run on the core** ([`record_of`]): the simulator's `TradingRecord`, field for field, from what
//! the core left ([`super::CoreRun`]): its sampled equity, its books' fills, its mounts' closed-trade ledgers and hook
//! failures, and its one publish.
//!
//! - The curve is the equity after each step, stamped as the simulator stamps it: the step's bars' open.
//! - The trades are the fills folded into round trips, each position on its slot's lot as the core's account holds it
//!   and each fill of a symbol a conversion pair books at the closed block's rate of its step's open, below
//!   (`vike_analytics::reconstruct_trades_booked`, [`super::CoreRun::lots`]), each one's excursions
//!   read off its symbol's bars by the one excursion law (`vike_analytics::excursions::mae_mfe`'s, over the trade's
//!   own window of them, cut by search: `mae_mfe_window`); a trade of a symbol the run holds no bars of keeps 0 for
//!   both, and one data warning names those trades ([`NoteBacktestEvents::CoreNoExcursion`]).
//! - The closed-trade block is the run's fills booked through one ledger on the account's terms
//!   (`vike_trade_ledger::TradeClosedLedger::with_account`), each step's bars marked as they close (`mark_bar`, then
//!   `mark_close` at the step's open), the open lots at their symbol's last close: the one law, fed as the simulator
//!   feeds it, so the account statistics and the buy-and-hold line are figures. A symbol a conversion pair books
//!   (decision 0243) books and marks in the account's money at the pair's rate of its step's open
//!   (`vike_execution::ConversionSeries::rate_at`, the rate the core admitted there), its commission times that rate;
//!   a commission the run states as a money amount (`vike_model::Commission::is_in_account_currency`) is the account's
//!   dollars already and is booked as stated, here and in the trades. A vector run's block is this same fold over the
//!   kernel's fills ([`closed_block`], `crate::run::vector_route`'s record), so the two routes cannot book it apart.
//! - A portfolio's mounts are the publish's rows, matched by mount id, each with its own ledger's counts, through the
//!   one row body (`crate::run::dispatch::mounts::mount_row`); what no mount holds is the publish's residual row. A
//!   mount the publish has no row of, or one it shows trading with no ledger, is an error, never a zero.
//! - The dropped orders are the core's denials it keeps (the newest `vike_execution::DENIED_ORDERS_KEPT`,
//!   `vike_execution::CoreSnapshot::denied_orders`)
//!   and the rejections it keeps (the newest as many, `vike_core::history::CoreStepper::rejections`), in time order,
//!   each by its own refusal: neither carries the order's size or weight, so both are NaN, the record's "unknown"
//!   (`vike_model::OrderDrop`'s); when the core denied or its books rejected more than it kept, one data warning each
//!   says how many ([`NoteBacktestEvents::CoreDenialsTruncated`], [`NoteBacktestEvents::CoreRejectionsTruncated`]).
//!   Beside them, every order no bar is left to fill ([`super::CoreRun::dropped_at_end`]: its size known; its reason
//!   `vike_model::RefusalBacktestOrder::NoBarLeftToFill` for a market order still live, `PlacedAfterLastMoment` for
//!   one an `on_stop` left resting), all of them kept.
//! - The data warnings start with the run's own (`super::CoreRun::warnings`: a slot read at its kept row's tick).
//! - The forecasts are empty, which one line says ([`NoteBacktestEvents::CoreForecastsUnread`]).

use std::ops::Range;

use vike_analytics::record::DataWarning;
use vike_analytics::results::TradingResultsMounts;
use vike_analytics::{TradingRecord, TradingRecordSimulator, TradingRecordSource};
use vike_execution::{ConversionSeries, MountViewKind};
use vike_marketdata::{Bar, Symbol};
use vike_model::events::{FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{Asset, ContractValue, Fill, OrderDrop, Trade, Venue};
use vike_trade_ledger::{
    TradeClosedAccountTerms, TradeClosedLedger, TradeClosedMetrics, TradeClosedTerms,
};

use super::CoreRun;
use crate::HarnessError;
use crate::run::data_notes::NoteBacktestEvents;
use crate::run::dispatch::mounts::{MountFigures, mount_row};
use crate::run::profile::ProfileBacktest;
use crate::run::refusals::RefusalBacktestProfile;

/// The record of `run`, a run of `profile` on the core over `conversions`, the run's conversion pairs (the module doc);
/// `commission_in_account_currency` is the run's `vike_simulator::StrategyEngineConfig::commission_in_account_currency`,
/// what its books were told (`super::book::paper_book_of`). The run's sampled curves MOVE into the record
/// ([`super::CoreSamples::equity`], [`super::CoreSamples::per_symbol`]: megabytes a long run would copy), so `run`
/// is left without them; its steps' closes stay.
pub(crate) fn record_of(
    run: &mut CoreRun,
    profile: &ProfileBacktest,
    conversions: &[ConversionSeries],
    commission_in_account_currency: bool,
) -> Result<TradingRecord, HarnessError> {
    let mut data_warnings = run.warnings.clone();
    // each step's open, read once for the round trips, the closed block and the record's own stamps
    let opens: Vec<i64> = run.samples.ts.iter().map(|ts| ts - run.bar_ms).collect();
    let booked_at = |symbol: Symbol, open: i64| rate_booked_at(conversions, symbol, open);
    let trades =
        trades_of(run, &opens, booked_at, commission_in_account_currency, &mut data_warnings);
    let slots: Vec<(Symbol, &[Bar])> =
        run.bars.iter().map(|(slot, bars)| (Symbol::new(slot), bars.as_slice())).collect();
    let last_open = opens.last().copied().unwrap_or(i64::MIN);
    let base = ContractValue::default();
    let mark = |symbol: Symbol| mark_at_end(&slots, conversions, last_open, base, symbol);
    let closed_trades = run.closed_terms.map(|terms| {
        let (fills, as_stated) = (&run.fills, commission_in_account_currency);
        closed_block(fills, &slots, &opens, profile, terms, base, conversions, as_stated)
    });
    let source = TradingRecordSource::Backtest(simulator_of(run, &mut data_warnings));
    data_warnings.push(DataWarning::of(&NoteBacktestEvents::CoreForecastsUnread));
    let portfolio = &run.snapshot.portfolio;
    let (final_equity, funding_paid, commissions_paid) =
        (portfolio.equity, portfolio.funding_paid, portfolio.commissions_paid);
    let mut record = TradingRecord {
        source,
        n_trades: trades.len(),
        trades,
        equity_curve: std::mem::take(&mut run.samples.equity),
        final_equity,
        // the runs that keep a slot's curve (`super::CoreSamples::per_symbol`)
        per_symbol_pnl: run
            .samples
            .per_symbol
            .iter()
            .map(|(slot, curve)| (slot.clone(), curve.last().copied().unwrap_or(0.0)))
            .collect(),
        per_symbol_curves: std::mem::take(&mut run.samples.per_symbol),
        equity_timestamp: opens,
        funding_paid,
        commissions_paid,
        data_warnings,
        closed_trades,
        strategy_failures: run.failures.clone(),
        ..TradingRecord::default()
    };
    if profile.is_portfolio() {
        record.mounts = Some(mount_rows(run, profile, mark)?);
    }
    Ok(record)
}

/// `run`'s fills folded into round trips, each with its excursions over its symbol's bars (the module doc): a fill a
/// conversion pair books at the rate `booked_at` says of its step's open (the last of `opens`, the steps' opens, at
/// or before its stamp: the closed block's bar), its commission in that pair's quote, as its book stated it
/// (`vike_paper::ExecutionClientPaper::with_converted_quote`), or in the account's dollars, as stated, when
/// `commission_in_account_currency` (the run states it as a money amount, and its book said so:
/// `vike_paper::ExecutionClientPaper::with_commission_in_account_currency`).
fn trades_of(
    run: &CoreRun,
    opens: &[i64],
    booked_at: impl Fn(Symbol, i64) -> Option<(Asset, f64)>,
    commission_in_account_currency: bool,
    warnings: &mut Vec<DataWarning>,
) -> Vec<Trade> {
    let open_of =
        |ts: i64| opens.get(opens.partition_point(|&o| o <= ts).saturating_sub(1)).copied();
    // a symbol no pair books has no rate at any open: asked first, so a run that converts nothing searches no step
    let rate_of = |f: &FillEvent| {
        booked_at(f.symbol, f.timestamp)?;
        booked_at(f.symbol, open_of(f.timestamp)?)
    };
    let events: Vec<FillEvent> = run
        .fills
        .iter()
        .zip(0u64..)
        .map(|(fill, n)| FillEvent {
            commission_asset: booked_at(fill.symbol, fill.timestamp)
                .map(|(quote, _)| if commission_in_account_currency { Asset::USD } else { quote }),
            ..fill_event(fill, run.venue, n)
        })
        .collect();
    let lot_of = |symbol| run.lots.iter().find(|(s, _)| *s == symbol).and_then(|&(_, lot)| lot);
    let mut trades =
        vike_analytics::reconstruct_trades_booked(&events, i64::MIN, rate_of, lot_of).1;
    let mut unserved: Vec<String> = Vec::new();
    let mut unserved_trades = 0;
    for trade in &mut trades {
        let Some((_, bars)) = run.bars.iter().find(|(slot, _)| *slot == trade.symbol) else {
            unserved_trades += 1;
            if !unserved.contains(&trade.symbol) {
                unserved.push(trade.symbol.clone());
            }
            continue;
        };
        let direction = if trade.is_long { 1 } else { -1 };
        // `mae_mfe`'s window, its stamps' bars, found by search in the series' time order: its filter read the whole
        // series per trade, quadratic in a long run (EURUSD 1h, 74 385 bars: +22 000 instructions a bar)
        let from = bars.partition_point(|b| b.timestamp < trade.entry_timestamp);
        let to = bars.partition_point(|b| b.timestamp <= trade.exit_timestamp).max(from);
        let window = &bars[from..to];
        let (mae, mfe) = vike_analytics::excursions::mae_mfe_window(trade, window, Some(direction));
        trade.mae = mae;
        trade.mfe = mfe;
    }
    if unserved_trades > 0 {
        let note = NoteBacktestEvents::CoreNoExcursion {
            trades: unserved_trades,
            symbols: unserved.join(", "),
        };
        warnings.push(DataWarning::of(&note));
    }
    trades
}

/// `fill`, the `n`-th of the run, as the fill event the trade fold reads: one-way, on `venue`, its order unnamed.
pub fn fill_event(fill: &Fill, venue: Venue, n: u64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::paper(OrderIdKey::default(), n),
        order_client_id: OrderIdKey::default(),
        venue,
        symbol: fill.symbol,
        side: fill.side,
        last_qty: fill.size,
        last_price: fill.price,
        commission: fill.commission,
        commission_asset: None,
        liquidity_side: LiquiditySide::from_maker(fill.is_maker),
        timestamp: fill.timestamp,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// **The closed-trade block of a run's `fills` over `slots`** (each slot's symbol and bars, in filing order) under
/// `terms` (the module doc), `opens` its steps' opens: the ONE fold a run on the core and a vector run book it by
/// (`crate::run::vector_route`'s record hands it the kernel's fills). At each step, the fills stamped at or before its
/// bars' open booked (a fill at a bar's close books on the step after it, at the bar its stamp falls in), then every
/// slot's bar of the step marked and the step's close sampled; the fills after the last step's open booked last; the
/// open lots marked at each slot's last close ([`mark_at_end`]). One ledger of one contract value, `base` (the core's
/// default, linear: its `knobs` refuse every other; a vector run's account multiplier), so each fill books at it and
/// its commission in the account's money; a symbol a conversion pair books, at the rate of its bar's open
/// ([`rate_booked_at`]: its value in the account's money, and the factor its commission is booked times: one when
/// `commission_in_account_currency`, a money amount the run states, booked as stated), and its bars marked at their
/// step's, the value its pair in `conversions` steps to there ([`pair_value_at`]: the same rate). A run of one slot no
/// pair converts marks each stretch of steps that book no fill and step through the slot's bars in one call
/// (`vike_trade_ledger::TradeClosedLedger::mark_bars`, to the bit the per-step `mark_bar` and `mark_close`).
/// How often: once a run that keeps the block, after its last step.
pub(crate) fn closed_block(
    fills: &[Fill],
    slots: &[(Symbol, &[Bar])],
    opens: &[i64],
    profile: &ProfileBacktest,
    terms: TradeClosedTerms,
    base: ContractValue,
    conversions: &[ConversionSeries],
    commission_in_account_currency: bool,
) -> TradeClosedMetrics {
    // a symbol's value at `open`, and the factor its commission is booked times
    let booked = |symbol: Symbol, open: Option<i64>| match open
        .and_then(|o| rate_booked_at(conversions, symbol, o))
    {
        Some((_, rate)) => (
            base.in_account(rate).unwrap_or(base),
            if commission_in_account_currency { 1.0 } else { rate },
        ),
        None => (base, 1.0),
    };
    let account = TradeClosedAccountTerms {
        risk_free_rate: terms.risk_free_rate,
        ..TradeClosedAccountTerms::new(profile.account.initial_capital)
    };
    let mut ledger = TradeClosedLedger::new(terms.options)
        .with_account(account)
        .with_room_for_marks(opens.len());
    let mut closes: Vec<Option<f64>> = vec![None; slots.len()];
    // each slot's first bar not before this step's open: the opens and every slot's bars strictly increase, so these
    // cursors only move on, never a search over the series a step (EURUSD 1h, 74 385 bars: ~185 instructions a bar)
    let mut unspent = vec![0usize; slots.len()];
    // each slot's pair, found once by name (`booked_at`'s: the first that books it), and each pair's cursor, stepped
    // by every step's open before its marks (a name compare and a rate search a step: ~430 instructions a bar)
    let pair_of: Vec<Option<usize>> = slots
        .iter()
        .map(|(symbol, _)| {
            conversions.iter().position(|c| c.symbols.iter().any(|s| s == symbol.as_str()))
        })
        .collect();
    let mut cursors = vec![(0, 0..0, base); conversions.len()];
    // a run of one slot no pair converts: each step's mark is the slot's bar at `base`, so the steps between two that
    // book a fill are marked in one call (`TradeClosedLedger::mark_bars`, the per-step pair's bits)
    let one_slot = match slots {
        [(symbol, bars)] if pair_of[0].is_none() => Some((*symbol, *bars)),
        _ => None,
    };
    let mut fills = fills.iter().peekable();
    let mut step = 0;
    while let Some(&open) = opens.get(step) {
        // a fill's bar is the last step's open at or before its stamp; the fills are in time order, so one booked here
        // is stamped after the step before's open: its bar is this step's, or the one before
        while let Some(fill) = fills.next_if(|f| f.timestamp <= open) {
            let bar = if fill.timestamp == open { step } else { step.saturating_sub(1) };
            let (value, rate) = booked(fill.symbol, opens.get(bar).copied());
            ledger.apply(fill, "", bar, value, rate);
        }
        if let Some((symbol, bars)) = one_slot {
            let at = &mut unspent[0];
            while bars.get(*at).is_some_and(|b| b.timestamp < open) {
                *at += 1;
            }
            // this step and those after it that book no fill, as long as each one's open is the slot's next bar's
            let due = fills.peek().map_or(i64::MAX, |f| f.timestamp);
            let span = (opens[step..].iter().zip(&bars[*at..]).enumerate())
                .take_while(|&(j, (&o, b))| b.timestamp == o && (j == 0 || o < due))
                .count();
            if span > 0 {
                let run = &bars[*at..*at + span];
                ledger.mark_bars(symbol, step, run, base);
                closes[0] = run.last().map(|b| b.close);
                (*at, step) = (*at + span, step + span);
                continue;
            }
        }
        for (((symbol, bars), close), at) in slots.iter().zip(&mut closes).zip(&mut unspent) {
            while bars.get(*at).is_some_and(|b| b.timestamp < open) {
                *at += 1;
            }
            if let Some(bar) = bars.get(*at).filter(|b| b.timestamp == open) {
                ledger.mark_bar(*symbol, step, &bar.path_points());
                *close = Some(bar.close);
            }
        }
        for (pair, cursor) in conversions.iter().zip(&mut cursors) {
            pair_value_at(pair, cursor, open, base);
        }
        ledger.mark_close(open, |symbol| {
            let at = slots.iter().position(|(s, _)| *s == symbol)?;
            Some((closes[at]?, pair_of[at].map_or(base, |p| cursors[p].2)))
        });
        step += 1;
    }
    // stamped after the last step's open: its bar is the last
    let last = opens.len().saturating_sub(1);
    for fill in fills {
        let (value, rate) = booked(fill.symbol, opens.get(last).copied());
        ledger.apply(fill, "", last, value, rate);
    }
    let last_open = opens.last().copied().unwrap_or(i64::MIN);
    ledger.metrics(|symbol| mark_at_end(slots, conversions, last_open, base, symbol))
}

/// The quote `symbol` converts and the rate it books at in the moment opening at `open` (decision 0243): its pair's
/// rate there, the one its core admitted (`vike_core::history::CoreStepper::conversion`), one where the pair has
/// none; `None` for a symbol no pair books, held at the run's one value as it always was. How often: a few times a
/// round trip, once a fill of the block; inlined as the closure it replaced was.
#[inline]
fn rate_booked_at(
    conversions: &[ConversionSeries],
    symbol: Symbol,
    open: i64,
) -> Option<(Asset, f64)> {
    let pair = conversions.iter().find(|c| c.symbols.iter().any(|s| s == symbol.as_str()))?;
    Some((pair.quote_currency, pair.rate_at(open).map_or(1.0, |r| r.account_per_quote.get())))
}

/// `symbol`'s mark at the run's end: its slot's last close among `slots`, and `base` in the account's money at the
/// rate it books at in the last step's opening at `last_open` ([`rate_booked_at`]); `None` for a symbol no slot holds
/// a bar of. What the open lots and a portfolio's mount rows are marked at.
fn mark_at_end(
    slots: &[(Symbol, &[Bar])],
    conversions: &[ConversionSeries],
    last_open: i64,
    base: ContractValue,
    symbol: Symbol,
) -> Option<(f64, ContractValue)> {
    let (_, bars) = slots.iter().find(|(s, _)| *s == symbol)?;
    let value = rate_booked_at(conversions, symbol, last_open)
        .map_or(base, |(_, rate)| base.in_account(rate).unwrap_or(base));
    Some((bars.last()?.close, value))
}

/// The value at `open` of a symbol `pair` books (`base` at its rate there, one where it has none: [`rate_booked_at`]'s), stepped
/// on `cursor` by the shared law (`ConversionSeries::rate_of_closed`, `ConversionSeries::steady_span`), the
/// simulator's booking cursor's: how many of the pair's bars had closed by the last open asked, the opens its answer
/// stands through, and the value at it. The opens asked only move on. How often: once per step and pair of a
/// converting core run's closed-trade block; the rate read once per pair bar and once per turn to one-to-one.
fn pair_value_at(
    pair: &ConversionSeries,
    (closed, steady, value): &mut (usize, Range<i64>, ContractValue),
    open: i64,
    base: ContractValue,
) -> ContractValue {
    if !steady.contains(&open) {
        while pair.bars.get(*closed).is_some_and(|b| b.closed_at(pair.interval_ms, open)) {
            *closed += 1;
        }
        *steady = pair.steady_span(*closed, open);
        let rate = pair.rate_of_closed(*closed, open).map_or(1.0, |r| r.account_per_quote.get());
        *value = base.in_account(rate).unwrap_or(base);
    }
    *value
}

/// The counters a simulator's record carries that the core answers: its maker and taker fills, the warmup it gated on
/// ([`super::CoreRun::warmup`]), and the orders it denied, its books rejected and no bar is left to fill, in time order
/// (the module doc), with the warning when it kept fewer denials than it made.
fn simulator_of(run: &CoreRun, warnings: &mut Vec<DataWarning>) -> TradingRecordSimulator {
    let maker_fills = run.fills.iter().filter(|f| f.is_maker).count() as u64;
    let taker_fills = run.fills.len() as u64 - maker_fills;
    let denied = run.snapshot.denied_orders.as_deref().unwrap_or_default();
    let drop_of = |symbol: Symbol, code: vike_errors::ErrorCode| OrderDrop {
        symbol,
        reason: vike_errors::KeptError::from(code),
        size: f64::NAN,
        weight: f64::NAN,
    };
    let denials = denied.iter().map(|view| {
        let event = &view.event;
        let code = match (event.error, &event.denial) {
            (Some(error), _) => error.written(),
            (None, Some(denial)) => denial.error_code(),
            (None, None) => vike_model::RefusalOrderDenial::Unstated.error_code(),
        };
        (event.timestamp, drop_of(view.symbol, code))
    });
    let rejections = run.rejections.iter().map(|r| (r.at, drop_of(r.symbol, r.error.written())));
    let at_end = run.dropped_at_end.iter().cloned();
    let mut dropped: Vec<(i64, OrderDrop)> = denials.chain(rejections).chain(at_end).collect();
    // stable: a denial and a rejection of one instant keep that order
    dropped.sort_by_key(|(at, _)| *at);
    let total = denied_total(run);
    let kept = denied.len();
    if total > kept as u64 {
        warnings.push(DataWarning::of(&NoteBacktestEvents::CoreDenialsTruncated { kept, total }));
    }
    let (kept, total) = (run.rejections.len(), run.rejections_total);
    if total > kept as u64 {
        warnings
            .push(DataWarning::of(&NoteBacktestEvents::CoreRejectionsTruncated { kept, total }));
    }
    let (dropped_at, dropped) = dropped.into_iter().unzip();
    TradingRecordSimulator {
        dropped,
        dropped_at,
        maker_fills,
        taker_fills,
        warmup: run.warmup,
        ..TradingRecordSimulator::default()
    }
}

/// How many orders the core denied over `run`, the newest it kept and those before them: the last kept denial's
/// sequence.
pub(super) fn denied_total(run: &CoreRun) -> u64 {
    let denied = run.snapshot.denied_orders.as_deref().unwrap_or_default();
    denied.last().map_or(0, |view| view.sequence)
}

/// When the core over `run` denied or its books rejected more orders than it kept, the time at or before which a
/// simulator's drop it holds no equal of may be one it cut: the later of its oldest kept denial's and its oldest kept
/// rejection's, of each list it cut (the simulator's record does not say which kind a drop is). `None` when it kept
/// them all.
pub(super) fn drops_cut_until(run: &CoreRun) -> Option<i64> {
    let denied = run.snapshot.denied_orders.as_deref().unwrap_or_default();
    let denials = denied.first().filter(|_| denied_total(run) > denied.len() as u64);
    let rejections =
        run.rejections.first().filter(|_| run.rejections_total > run.rejections.len() as u64);
    denials.map(|view| view.event.timestamp).max(rejections.map(|r| r.at))
}

/// A portfolio's rows: each mount's publish row (realized net of commissions plus open PnL) and its own ledger's counts, in
/// mount order, and what no mount holds, the publish's residual row (the module doc).
fn mount_rows(
    run: &CoreRun,
    profile: &ProfileBacktest,
    mark: impl Fn(Symbol) -> Option<(f64, ContractValue)> + Copy,
) -> Result<TradingResultsMounts, HarnessError> {
    let views = &run.snapshot.mounts;
    let unpublished = |row: String| RefusalBacktestProfile::RunEventsCoreRowUnpublished { row };
    let mut rows = Vec::with_capacity(profile.mounts.len());
    let mounts = profile.mounts.iter().zip(&run.closed).zip(&run.mount_ids).enumerate();
    for (at, ((mount, ledger), id)) in mounts {
        let view = views
            .iter()
            .find(|v| v.kind == MountViewKind::Mount && v.mount_id == *id)
            .ok_or_else(|| unpublished(format!("mounts[{at}]")))?;
        if ledger.is_none() && (view.position != 0.0 || view.realized_pnl != 0.0) {
            return Err(RefusalBacktestProfile::RunEventsCoreLedgerMissing { mount: at }.into());
        }
        let all = ledger.as_ref().map(|l| l.metrics(mark).all);
        let figures = MountFigures {
            all: all.as_ref(),
            pnl: view.realized_pnl + view.unrealized_pnl,
            leverage_refusals: 0,
            latched_at: None,
        };
        rows.push(mount_row(profile, at, mount, figures));
    }
    let residual = views
        .iter()
        .find(|v| v.kind == MountViewKind::Residual)
        .ok_or_else(|| unpublished("residual".to_string()))?;
    Ok(TradingResultsMounts {
        rows,
        unattributed_pnl: residual.realized_pnl + residual.unrealized_pnl,
    })
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod record_tests;
