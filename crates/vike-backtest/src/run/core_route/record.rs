//! **The record of a run on the core** ([`record_of`]): the simulator's `TradingRecord`, field for field, from what
//! the core left ([`super::CoreRun`]): its sampled equity, its books' fills, its mounts' closed-trade ledgers and hook
//! failures, and its one publish.
//!
//! - The curve is the equity after each step, stamped as the simulator stamps it: the step's bars' open.
//! - The trades are the fills folded into round trips, each position on its slot's lot as the core's account holds it
//!   (`vike_analytics::reconstruct_trades_on_lots`, [`super::CoreRun::lots`]), each one's excursions
//!   read off its symbol's bars by the one excursion law (`vike_analytics::excursions::mae_mfe`'s, over the trade's
//!   own window of them, cut by search: `mae_mfe_window`); a trade of a symbol the run holds no bars of keeps 0 for
//!   both, and one data warning names those trades ([`NoteBacktestEvents::CoreNoExcursion`]).
//! - The closed-trade block is the run's fills booked through one ledger on the account's terms
//!   (`vike_trade_ledger::TradeClosedLedger::with_account`), each step's bars marked as they close (`mark_bar`, then
//!   `mark_close` at the step's open), the open lots at their symbol's last close: the one law, fed as the simulator
//!   feeds it, so the account statistics and the buy-and-hold line are figures.
//! - A portfolio's mounts are the publish's rows, matched by mount id, each with its own ledger's counts, through the
//!   one row body (`crate::run::dispatch::mounts::mount_row`); what no mount holds is the publish's residual row. A
//!   mount the publish has no row of, or one it shows trading with no ledger, is an error, never a zero.
//! - The dropped orders are the core's denials it keeps (the newest 32, `vike_execution::CoreSnapshot::denied_orders`)
//!   and the rejections it keeps (the newest as many, `vike_core::history::CoreStepper::rejections`), in time order,
//!   each by its own refusal: neither carries the order's size or weight, so both are NaN, the record's "unknown"
//!   (`vike_model::OrderDrop`'s); when the core denied or its books rejected more than it kept, one data warning each
//!   says how many ([`NoteBacktestEvents::CoreDenialsTruncated`], [`NoteBacktestEvents::CoreRejectionsTruncated`]).
//!   Beside them, every order no bar is left to fill ([`super::CoreRun::dropped_at_end`]: its size known; its reason
//!   `vike_model::RefusalBacktestOrder::NoBarLeftToFill` for a market order still live, `PlacedAfterLastMoment` for
//!   one an `on_stop` left resting), all of them kept.
//! - The data warnings start with the run's own (`super::CoreRun::warnings`: a slot read at its kept row's tick).
//! - The forecasts are empty, which one line says ([`NoteBacktestEvents::CoreForecastsUnread`]).

use vike_analytics::record::DataWarning;
use vike_analytics::results::TradingResultsMounts;
use vike_analytics::{TradingRecord, TradingRecordSimulator, TradingRecordSource};
use vike_execution::MountViewKind;
use vike_marketdata::{Bar, Symbol};
use vike_model::events::{FillEvent, LiquiditySide, PositionSide, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{ContractValue, Fill, OrderDrop, Trade, Venue};
use vike_trade_ledger::{
    TradeClosedAccountTerms, TradeClosedLedger, TradeClosedMetrics, TradeClosedTerms,
};

use super::CoreRun;
use crate::HarnessError;
use crate::run::data_notes::NoteBacktestEvents;
use crate::run::dispatch::mounts::{MountFigures, mount_row};
use crate::run::profile::ProfileBacktest;
use crate::run::refusals::RefusalBacktestProfile;

/// The record of `run`, a run of `profile` on the core (the module doc).
pub(crate) fn record_of(
    run: &CoreRun,
    profile: &ProfileBacktest,
) -> Result<TradingRecord, HarnessError> {
    let mut data_warnings = run.warnings.clone();
    let trades = trades_of(run, &mut data_warnings);
    let marks: Vec<(Symbol, f64)> = run
        .bars
        .iter()
        .filter_map(|(slot, bars)| Some((Symbol::new(slot), bars.last()?.close)))
        .collect();
    let mark = |symbol: Symbol| {
        let (_, px) = marks.iter().find(|(s, _)| *s == symbol)?;
        Some((*px, ContractValue::default()))
    };
    let closed_trades = run.closed_terms.map(|terms| closed_block(run, profile, terms, mark));
    let source = TradingRecordSource::Backtest(simulator_of(run, &mut data_warnings));
    data_warnings.push(DataWarning::of(&NoteBacktestEvents::CoreForecastsUnread));
    let portfolio = &run.snapshot.portfolio;
    let mut record = TradingRecord {
        source,
        n_trades: trades.len(),
        trades,
        equity_curve: run.samples.equity.clone(),
        final_equity: portfolio.equity,
        // the runs that keep a slot's curve (`super::CoreSamples::per_symbol`)
        per_symbol_pnl: run
            .samples
            .per_symbol
            .iter()
            .map(|(slot, curve)| (slot.clone(), curve.last().copied().unwrap_or(0.0)))
            .collect(),
        per_symbol_curves: run.samples.per_symbol.clone(),
        equity_timestamp: run.samples.ts.iter().map(|ts| ts - run.bar_ms).collect(),
        funding_paid: portfolio.funding_paid,
        commissions_paid: portfolio.commissions_paid,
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

/// `run`'s fills folded into round trips, each with its excursions over its symbol's bars (the module doc).
fn trades_of(run: &CoreRun, warnings: &mut Vec<DataWarning>) -> Vec<Trade> {
    let events: Vec<FillEvent> =
        run.fills.iter().zip(0u64..).map(|(fill, n)| fill_event(fill, run.venue, n)).collect();
    let lot_of = |symbol| run.lots.iter().find(|(s, _)| *s == symbol).and_then(|&(_, lot)| lot);
    let mut trades = vike_analytics::reconstruct_trades_on_lots(&events, i64::MIN, lot_of).1;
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
        commission: fill.fee,
        commission_asset: None,
        liquidity_side: LiquiditySide::from_maker(fill.is_maker),
        timestamp: fill.timestamp,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// The closed-trade block of `run` under `terms` (the module doc): at each step, the fills stamped at or before its
/// bars' open booked (a fill at a bar's close books on the step after it, at the bar its stamp falls in), then every
/// slot's bar of the step marked and the step's close sampled; the fills after the last step's open booked last; the
/// open lots marked by `mark`. One dollar ledger, linear (`knobs` refuses every other), so each fill books at the
/// default contract value and its commission in the account's money.
fn closed_block(
    run: &CoreRun,
    profile: &ProfileBacktest,
    terms: TradeClosedTerms,
    mark: impl Fn(Symbol) -> Option<(f64, ContractValue)>,
) -> TradeClosedMetrics {
    let account = TradeClosedAccountTerms {
        risk_free_rate: terms.risk_free_rate,
        ..TradeClosedAccountTerms::new(profile.account.initial_capital)
    };
    let opens: Vec<i64> = run.samples.ts.iter().map(|ts| ts - run.bar_ms).collect();
    let mut ledger = TradeClosedLedger::new(terms.options)
        .with_account(account)
        .with_room_for_marks(opens.len());
    let slots: Vec<(Symbol, &[Bar])> =
        run.bars.iter().map(|(slot, bars)| (Symbol::new(slot), bars.as_slice())).collect();
    let mut closes: Vec<Option<f64>> = vec![None; slots.len()];
    // each slot's first bar not before this step's open: the opens and every slot's bars strictly increase, so these
    // cursors only move on, never a search over the series a step (EURUSD 1h, 74 385 bars: ~185 instructions a bar)
    let mut unspent = vec![0usize; slots.len()];
    let mut fills = run.fills.iter().peekable();
    for (step, &open) in opens.iter().enumerate() {
        // a fill's bar is the last step's open at or before its stamp; the fills are in time order, so one booked here
        // is stamped after the step before's open: its bar is this step's, or the one before
        while let Some(fill) = fills.next_if(|f| f.timestamp <= open) {
            let bar = if fill.timestamp == open { step } else { step.saturating_sub(1) };
            ledger.apply(fill, "", bar, ContractValue::default(), 1.0);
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
        ledger.mark_close(open, |symbol| {
            let at = slots.iter().position(|(s, _)| *s == symbol)?;
            Some((closes[at]?, ContractValue::default()))
        });
    }
    // stamped after the last step's open: its bar is the last
    for fill in fills {
        ledger.apply(fill, "", opens.len().saturating_sub(1), ContractValue::default(), 1.0);
    }
    ledger.metrics(mark)
}

/// The counters a simulator's record carries that the core answers: its maker and taker fills, and the orders it
/// denied, its books rejected and no bar is left to fill, in time order (the module doc), with the warning when it
/// kept fewer denials than it made.
fn simulator_of(run: &CoreRun, warnings: &mut Vec<DataWarning>) -> TradingRecordSimulator {
    let maker_fills = run.fills.iter().filter(|f| f.is_maker).count() as u64;
    let taker_fills = run.fills.len() as u64 - maker_fills;
    let denied = run.snapshot.denied_orders.as_deref().unwrap_or_default();
    let drop_of = |symbol: String, code: vike_errors::ErrorCode| OrderDrop {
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
        (event.timestamp, drop_of(view.symbol.to_string(), code))
    });
    let rejections =
        run.rejections.iter().map(|r| (r.at, drop_of(r.symbol.to_string(), r.error.written())));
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
