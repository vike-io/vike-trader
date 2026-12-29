//! **A bar run on the vectorized kernel** (`[run] engine = "vector"`, the vector door's spec of 2026-12-27): the
//! strategy file's `vector` signals over the run's whole history at once, sized by the file's size and filled at the
//! next bar's open by `vike_backtest_vectorized::VectorBacktestEngine::run_sized`. History only: nothing here is a
//! live path.
//!
//! The dispatcher reads the same profile an event run reads and forks here after the loads both share (the strategy's
//! build, the data pre-flight, the conversion pairs, the bars), so a vector run is refused, warned and loaded in an
//! event run's words. What this module adds, in order ([`run`]):
//!
//! 1. the refusals only the loads can state (`knobs`' second half: conversion pairs of two intervals, a
//!    coin-margined symbol, an option commission, an input the strategy reads);
//! 2. the account's RATE law, replayed over the run's bars as a run on the core admits each rate
//!    ([`refuse_unbooked_rates`]): a close already stale when it arrives, or a jump past the cap, refuses the run at
//!    the moment the core is refused for, never booked at another rate;
//! 3. the strategy's signals as sides (`signals`), its size and lot step, the funding the profile attached as one
//!    rate a bar ([`funding_of`]) and the margin call `risk.maint_margin` arms;
//! 4. the kernel's run, ALWAYS told the bar's length (a rate's age is judged at the deciding bar's close), and its
//!    record as the run reports it (`record`: the closed-trade block folded from the kernel's fills by the core
//!    route's own fold, for a run whose answer carries it: a single run, a walk's window; a search's point and a
//!    combinatorial path's group run on the bare kernel, as before the block was built, and say so in a line).
//!
//! Before any of it, at every door, [`engine_at`] answers which kind of run the profile asks for and refuses a vector
//! run by the first key it does not carry (`knobs`). The event route on the core is the reference: where the two
//! differ on what both carry, the core is right (`crates/vike-backtest/tests/vector_core.rs` holds them equal).

pub(crate) mod knobs;
mod record;
mod signals;

use std::ops::Deref;

use vike_analytics::TradingRecord;
use vike_backtest_vectorized::{Matrix, VectorBacktestEngine};
use vike_execution::{Account, BalanceMode, ConversionSeries};
use vike_marketdata::interval::{bar_close, interval_ms};
use vike_marketdata::{Bar, FundingRatePoint, Symbol};
use vike_model::run_request::engine::RunEngine;
use vike_model::{Commission, ContractValue, Venue};
use vike_simulator::StrategyEngineConfig;

use self::knobs::VectorUnbuilt;
use crate::HarnessError;
use crate::run::profile::{EventsDoor, ProfileBacktest, engine_mode};
use crate::run::refusals::RefusalBacktestProfile;

/// The first line of every door's body, before `crate::run::profile::refuse_unbuilt_events`: the KIND of run the
/// profile asks for (`raw` its `run.engine`), a vector run refused here by the first thing it does not carry at
/// `door` (`knobs::refuse_unbuilt`), so no door hands a vector profile to the events unasked.
pub(crate) fn engine_at(
    raw: Option<&str>,
    profile: &ProfileBacktest,
    door: EventsDoor,
) -> Result<RunEngine, HarnessError> {
    let engine = engine_mode(raw)?;
    if engine == RunEngine::Vector {
        knobs::refuse_unbuilt(profile, door)?;
    }
    Ok(engine)
}

/// The vector run of `profile` over `series`, the bar lane's loaded slots: exactly one, its name and its bars (the
/// module doc's steps 1 to 4). `params` is the bar lane's resolved configuration (`crate::run::bar_engine_params`,
/// then the run's inputs, conversions and funding: what an event run would step), `costs` the run's commission and
/// slippage, and `header_commission` the commission the strategy itself states
/// (`vike_model::Strategy::commission_stated`), which a `percent_of_equity` size reserves. `block` is whether the
/// run's answer carries the closed-trade block `params` asks for: `false` for a search's point and a combinatorial
/// path's group, which keep no fills (the block would double their cost).
///
/// # Errors
/// What a vector run does not carry, a rate the account's law refuses, signals that are not one a bar, and what the
/// kernel itself refuses, each in its own words.
pub(crate) fn run<B: Deref<Target = [Bar]>>(
    profile: &ProfileBacktest,
    params: &StrategyEngineConfig,
    costs: &vike_model::Costs,
    header_commission: Commission,
    series: &[(String, B)],
    block: bool,
) -> Result<TradingRecord, HarnessError> {
    // `knobs` refused a profile of another number of series before anything was read
    let [(slot, bars)] = series else {
        return Err(VectorUnbuilt::Key("data.symbols").refusal(profile).into());
    };
    let (slot, bars): (&str, &[Bar]) = (slot.as_str(), &**bars);
    refuse_unbuilt_loaded(profile, params)?;
    // `knobs` refused an interval that is no length of time before anything was read
    let bar_ms = interval_ms(&profile.data.interval)
        .filter(|ms| *ms > 0)
        .ok_or_else(|| VectorUnbuilt::Key("data.interval").refusal(profile))?;
    let opens: Vec<i64> = bars.iter().map(|b| b.timestamp).collect();
    refuse_unbooked_rates(profile, &params.conversions, slot, &opens, bar_ms)?;

    let strategy = profile.one_strategy()?;
    let size = strategy.trade_size().map_err(|refused| {
        let (file, refused) = (strategy.file.clone(), refused.to_string());
        HarnessError::from(RefusalBacktestProfile::StrategyParamsRefused { file, refused })
    })?;
    let vector = strategy.build_vector()?;
    let sides = signals::sides_of(&strategy.file, &vector(bars, &strategy.params)?, bars.len())?;

    let column = |values: Vec<f64>| Matrix::new(values, bars.len(), 1);
    let funding = params
        .funding_schedule
        .iter()
        .find(|(symbol, _)| symbol == slot)
        .map_or_else(|| vec![0.0; bars.len()], |(_, points)| funding_of(points, &opens, bar_ms));
    // the venue table's schedule by the symbol's kept row, where the run states no commission (`KeptRows::commissions`)
    let kept_row_commission = params
        .fee_schedules
        .iter()
        .find(|(symbol, _)| symbol == slot)
        .map(|(_, schedule)| *schedule);
    // liquidation is switched by the event route's own key: absent or zero, the kernel asks the law nothing
    let margin_call = profile.risk.maint_margin_call();
    // the fills the closed-trade block is folded from, kept only for a run whose answer carries the block
    let mut fills = params.closed_trades.filter(|_| block).map(|_| Vec::new());
    let mut record = VectorBacktestEngine::run_sized(
        &column(bars.iter().map(|b| b.open).collect()),
        &column(bars.iter().map(|b| b.close).collect()),
        &column(bars.iter().map(|b| b.volume).collect()),
        &column(funding),
        &opens,
        &column(sides),
        // the lot step is `[risk] lot_size` alone, as a run on the core reads it
        &[(size.size, profile.risk.lot_size)],
        header_commission,
        costs,
        profile.account.initial_capital,
        profile.account.multiplier,
        &[slot.to_string()],
        true,
        &params.conversions,
        bar_ms,
        &[kept_row_commission],
        // whether that row states its money amount in the ledger's currency (`KeptRows::commissions_in_account_currency`)
        &[params.commission_schedules_in_account_currency.iter().any(|symbol| symbol == slot)],
        margin_call.as_ref(),
        fills.as_mut(),
    )
    .map_err(HarnessError::Data)?;
    record::finish(&mut record, profile, params, (slot, bars), &opens, fills.as_deref());
    Ok(record)
}

/// `Err` naming what `params` (the run's resolved configuration, after its loads) states that a vector run does not
/// carry: the half of `knobs` a profile alone cannot answer.
fn refuse_unbuilt_loaded(
    profile: &ProfileBacktest,
    params: &StrategyEngineConfig,
) -> Result<(), HarnessError> {
    let refused = if params.conversions.windows(2).any(|w| w[0].interval_ms != w[1].interval_ms) {
        VectorUnbuilt::Conversion
    } else if !params.contract_values.is_empty() || !params.coin_volume.is_empty() {
        VectorUnbuilt::Key("a coin-margined symbol of data.symbols")
    } else if !params.commission_underlyings.is_empty() {
        VectorUnbuilt::Key("the strategy file's option commission (a share of the underlying)")
    } else if !params.inputs.series.is_empty() {
        VectorUnbuilt::Key("strategy.inputs")
    } else {
        return Ok(());
    };
    Err(refused.refusal(profile).into())
}

/// **The account's rate law over the run's bars, as a run on the core admits each rate** (decision 0243;
/// `vike_core`'s `moment_intake_work`, whose loop this is): at each bar's open, the close of the pair's last bar that
/// had closed by then is offered once to an account that books `slot` in the pair's currency, judged at the bar's
/// CLOSE (`open + bar_ms`, the core's clock for the step) under the pairs' one window, twice their interval. The core
/// refuses a run one of whose rates its account refused (a close already stale when it arrives: bars longer than the
/// window; a jump past the cap), and so does this, at the same bar and in the law's own word, before the kernel books
/// anything.
///
/// # Errors
/// [`RefusalBacktestProfile::RunEngineVectorRate`] for the first rate the account refuses.
fn refuse_unbooked_rates(
    profile: &ProfileBacktest,
    conversions: &[ConversionSeries],
    slot: &str,
    opens: &[i64],
    bar_ms: i64,
) -> Result<(), HarnessError> {
    let refused = |why: &str, at_ms: i64| {
        let (symbol, why) = (slot.to_string(), why.to_string());
        HarnessError::from(RefusalBacktestProfile::RunEngineVectorRate { symbol, why, at_ms })
    };
    let Some(pair) = conversions.first() else {
        return Ok(());
    };
    let start = opens.first().copied().unwrap_or(0);
    let ledger =
        profile.account.account_currency.as_deref().unwrap_or(vike_model::DEFAULT_CURRENCY);
    let ledger = vike_model::currency_asset(ledger)
        .ok_or_else(|| refused("account-currency-empty", start))?;
    // the venue is a label here: the rate law reads none of it
    let venue = Venue::from_word(&profile.data.default_venue()).unwrap_or(Venue::User);
    let mut account = Account::new(1.0, venue, None, BalanceMode::Delta);
    let symbol = Symbol::new(slot);
    let booking: Vec<&ConversionSeries> =
        conversions.iter().filter(|c| c.symbols.iter().any(|s| s == slot)).collect();
    if booking.is_empty() {
        return Ok(());
    }
    for series in &booking {
        let base = ContractValue::linear(profile.account.multiplier);
        account
            .declare_quoted(symbol, series.quote_currency, base, ledger)
            .map_err(|why| refused(why, start))?;
    }
    account
        .set_quote_rate_ttl_ms(pair.interval_ms.saturating_mul(2))
        .map_err(|why| refused(why, start))?;
    for series in booking {
        let (mut closed, mut steady) = (0_usize, 0..0);
        for &open in opens {
            if steady.contains(&open) {
                continue;
            }
            while series.bars.get(closed).is_some_and(|b| b.closed_at(series.interval_ms, open)) {
                closed += 1;
            }
            steady = series.steady_span(closed, open);
            let Some(rate) = series.rate_of_closed(closed, open) else {
                continue;
            };
            let offer = Some((rate.account_per_quote.get(), rate.as_of_ms));
            let now = bar_close(open, bar_ms);
            account
                .admit_quoted(symbol, series.quote_currency, None, offer, ledger, now)
                .map_err(|why| refused(why, open))?;
            // a one-to-one answer is stamped at the moment asked: asked again at the next
            if series.par_where_missing && series.par_at(open) {
                steady = open..open;
            }
        }
    }
    Ok(())
}

/// The funding `points` of the run's symbol as the kernel reads them: one rate a bar, charged on the position the bar
/// holds, marked at its close. A point is owed by the position held at its instant, which is the bar that opened
/// last BEFORE it (a settlement at a bar's own open is the bar before's: the order filled at that open was not held
/// yet); points of one bar add up, and a point at or before the first open, or after the last close, charges nothing.
fn funding_of(points: &[FundingRatePoint], opens: &[i64], bar_ms: i64) -> Vec<f64> {
    let mut rates = vec![0.0; opens.len()];
    let end = opens.last().map_or(i64::MIN, |open| bar_close(*open, bar_ms));
    for point in points.iter().filter(|p| p.timestamp_ms <= end) {
        if let Some(bar) = opens.partition_point(|open| *open < point.timestamp_ms).checked_sub(1) {
            rates[bar] += point.rate;
        }
    }
    rates
}

#[cfg(test)]
#[path = "vector_route_tests.rs"]
mod vector_route_tests;
