//! **A bar run on the live core** (`[run] events = "core"`, the core-route plan's R4): the profile's bars, costs and
//! strategies stepped through `vike_core::history::CoreStepper`, the fold paper and live run, in place of the
//! simulator, and the record it reports (`record`).
//!
//! The bar lane builds the run's strategies for the core before anything is read (`mounts::strategies_of`). Under
//! `events = "core"` it builds those alone and reads the run's inputs and costs off them: a run on the core never
//! builds the simulator's strategy. Under `"both"` it builds the simulator's strategies first (as a `simulator` run
//! does) and the core's beside them, each engine its own instance, and reads inputs and costs off the simulator's; a
//! file with no core build (`RunEventsStrategyNoCore`) is refused in that build step under either word, before the
//! run's laws, ledger and data are judged and before the knobs of step 1. [`prepare`]
//! runs before the bar lane loads its bars, on what it resolved by then (its configuration,
//! `crate::run::bar_engine_params`, and the run's inputs and conversions):
//!
//! 1. refuses every knob the core does not carry yet, by its profile key (`knobs`);
//! 2. holds the run's strategies built for the core.
//!
//! [`run_on_core`] then takes the rest (the funding and the loaded bars, in the order the simulator holds them), and:
//!
//! 3. refuses a knob again, for what the load set (an input that became the main series);
//! 4. builds one paper book a slot under the run's costs and `[exchange]` keys (`book`), keeping each book's fill
//!    capture: the run's fills are read from there;
//! 5. mounts the run's strategies (`mounts`), then builds one engine over the books, the run's venue and its first slot,
//!    the others its extra symbols, its risk gate the profile's `[risk]` limits with the tick each slot's strategy reads
//!    (`ticks`: each slot its own, with the kept-tick warning), on one dollar ledger at the run's capital; hands the
//!    core the account rules of `[risk]`, the margin call `risk.maint_margin` arms (`vike_core::CoreConfig::margin_call`,
//!    the live watchdog's: judged at each moment's closes, its cut a reduce-only market close the slot's book fills at
//!    the next bar's open), the `in_bar.fill_at_close` mounts, `in_bar.reduce_only_at_fill`'s answer
//!    (`vike_core::CoreConfig::rests_reduce_only_while_flat`) and each series' trading calendar (its
//!    market day: `crate::run::KeptRows::calendars`); a converting run's account (decision 0243) declares each slot a
//!    pair books quoted in that pair's currency, then judges every rate by one window, twice the pairs' interval, the
//!    simulator's (`vike_execution::ConversionSeries::stale_at`), and each such slot's book fills in that quote; under
//!    `run.decide = "simultaneous"` it hands the core the run's instruments by name (`CoreStepper::cross_section`), the
//!    order a moment's fills, bars and steps then walk, so no order of `data.symbols` moves the run;
//! 6. files every slot's bars, each slot's detail tape (`data.detail_interval`) beside them, whose shorter bars then
//!    judge the slot's book as a live core's shorter series does, and each conversion pair (`CoreStepper::conversion`:
//!    its rates admitted inside the core's loop, at each moment's open), each slot's stored funding before its last
//!    close (`run.attach_funding`, `CoreStepper::funding`: each settlement charged at its instant on the position the
//!    account holds then, at the stored mark else the last close) and folds them to their end in one history run
//!    (`CoreStepper::run_sampled`, which steps at each close of either), told after every step what the equity curve
//!    keeps at a close of the slots' bars ([`CoreSampler`]), then the deadlines after the last close,
//!    then every mount's `on_stop` (`CoreStepper::stop_mounts`), as the simulator ends its run;
//! 7. answers a fault (the core's safe state) as the run's refusal, never as a record, and so a rate its engine
//!    refused (`CoreStepper::quote_rate_refusals`: `knobs`'s conversion refusal, the one a run is refused by when it
//!    states pairs of two intervals);
//! 8. keeps each mount's closed-trade ledger and hook failures, the orders the books rejected, the orders no bar
//!    is left to fill (a market order still live, an order an `on_stop` left resting: each a dropped order of the
//!    record), and the published snapshot.
//!
//! A sweep's point takes the same steps (`crate::run::run_backtest`'s search-point arm, and
//! `crate::run::run_backtest_over_bars` for a search that holds its bars), over the views the search loaded once
//! (`crate::run::BarTapes`): a whole, tagged view is filed as it is held, no bar copied, and a detail tape is copied
//! once, here. Each point steps its own core on its worker's thread and drops it at the run's end. A walk-forward's
//! window and a permutation test's history take the same steps through `crate::run::run_backtest_over_bars`: a
//! permuted history is a whole view, a window a narrower one, copied once into its own buffer (the core's input form),
//! and a searched walk copies each training half once for all its points (`crate::walkforward::runner::hold_training`).
//!
//! The core's own laws that would write lines of their own (its drawdown latch, a mount's budget stop) never run here:
//! `drive` leaves the latch off, and `knobs` refuses the keys that would arm a mount's budget or a trading status. Nothing here reads the simulator or its engine: the two meet only in what the bar lane resolved for
//! both, and, under `[run] events = "both"`, in `both`, which holds the simulator's run of the same profile against
//! this one's.

pub(crate) mod both;
pub mod record;

mod book;
mod knobs;
pub(crate) mod mounts;
mod ticks;
mod warmup_floor;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use vike_analytics::record::DataWarning;
use vike_core::history::{CoreRead, CoreRejection, CoreStepper, SeriesId, StepSink};
use vike_core::{CoreConfig, LiveBroker};
use vike_execution::{Account, BalanceMode, CoreSnapshot, Engine, ExecutionClient};
use vike_marketdata::interval::{BarInterval, interval_ms};
use vike_marketdata::{Bar, BarSeriesShared, Symbol};
use vike_model::{
    Fill, InstrumentKey, MountId, OrderDrop, SeriesKey, Strategy, StrategyFailures, Venue,
};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};
use vike_risk::RiskGate;
use vike_simulator::StrategyEngineConfig;
use vike_trade_ledger::{TradeClosedLedger, TradeClosedTerms};

use crate::HarnessError;
use crate::run::profile::{EventsEngine, ProfileBacktest};
use crate::run::refusals::RefusalBacktestProfile;

/// The run's strategies built for the core before its bars load ([`prepare`]), in mount order, and the `run.events`
/// word it runs under (`core` or `both`, which its refusals name).
pub(crate) struct CorePrepared {
    strategies: Vec<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>>,
    events: EventsEngine,
}

/// Steps 1 and 2 of the module doc for `events`: `Err` naming the first knob of `params` (and `profile`) the core does
/// not carry, else `strategies`, the run's built for the core (`mounts::strategies_of`), held for [`run_on_core`].
pub(crate) fn prepare(
    profile: &ProfileBacktest,
    params: &StrategyEngineConfig,
    strategies: Vec<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>>,
    events: EventsEngine,
) -> Result<CorePrepared, HarnessError> {
    knobs::refuse_unbuilt(params, profile, events)?;
    Ok(CorePrepared { strategies, events })
}

/// What a run on the core leaves for its record ([`record::record_of`]).
pub(crate) struct CoreRun {
    /// The core's one publish, at the run's end.
    pub(crate) snapshot: Arc<CoreSnapshot>,
    /// Every fill the paper books made, in time order (a book's own order kept among fills of one instant).
    pub(crate) fills: Vec<Fill>,
    /// Each mount's closed-trade ledger as the core booked it, in mount order; `None` for a mount that never filled.
    pub(crate) closed: Vec<Option<TradeClosedLedger>>,
    /// What every mount's strategy said its hooks failed with, together (`vike_model::Strategy::failures`), its
    /// `on_stop` at the run's end included.
    pub(crate) failures: StrategyFailures,
    /// The newest orders a paper book rejected, in delivery order, as many as the denials the core keeps
    /// (`vike_core::history::CoreStepper::rejections`).
    pub(crate) rejections: Vec<CoreRejection>,
    /// How many orders the paper books rejected, those [`Self::rejections`] no longer holds included
    /// (`vike_core::history::CoreStepper::rejections_total`).
    pub(crate) rejections_total: u64,
    /// The orders no bar is left to fill that a book still held at the run's end (a market order, an order an
    /// `on_stop` placed), each beside the stop's time, dropped (`vike_core::history::CoreStepper::stop_mounts`).
    pub(crate) dropped_at_end: Vec<(i64, OrderDrop)>,
    /// The run's own data warnings so far: each slot read at its kept row's tick (`ticks`).
    pub(crate) warnings: Vec<DataWarning>,
    /// The closed-trade block's terms (`StrategyEngineConfig::closed_trades`), `None` when the report keeps none.
    pub(crate) closed_terms: Option<TradeClosedTerms>,
    /// Each mount's id, in mount order: what its publish row ([`CoreSnapshot::mounts`]) is found by.
    pub(crate) mount_ids: Vec<MountId>,
    /// The run's one venue.
    pub(crate) venue: Venue,
    /// What the run kept after each step.
    pub(crate) samples: CoreSamples,
    /// Each slot and its bars as the core read them (stamped with the slot), in filing order.
    pub(crate) bars: Vec<(String, Arc<Vec<Bar>>)>,
    /// The run's bar width, ms: a step closes at its bars' open plus this.
    pub(crate) bar_ms: i64,
    /// Each slot's lot in the core's grid (`vike_model::RiskLimits::grid_for`), in filing order: the size grid its
    /// account holds the slot's position on, which its round trips are folded on too.
    pub(crate) lots: Vec<(Symbol, Option<f64>)>,
    /// The warmup the run gated its mounts' bar steps on, the largest of theirs (each strategy's own raised to
    /// `data.warmup`, `warmup_floor::StrategyWarmupFloor`).
    pub(crate) warmup: usize,
}

/// What [`CoreSampler`] keeps after each step of the run. The run's record takes the two curves out
/// ([`record::record_of`]); the closes stay.
#[derive(Debug, Default)]
pub(crate) struct CoreSamples {
    /// Each step's close, epoch ms.
    pub(crate) ts: Vec<i64>,
    /// The account's equity at each step (`vike_execution::Engine::resolved_equity`, the publish's figure).
    pub(crate) equity: Vec<f64>,
    /// Each slot's PnL at each step, a run of one slot's too: its closed portions' and its open position's at the step's
    /// close, BEFORE commission, as the simulator's record carries it (the run's commission is the record's
    /// `commissions_paid`).
    pub(crate) per_symbol: Vec<(String, Vec<f64>)>,
}

/// Run `profile` on the core over `bars` (its slots, in the order the simulator holds them, each a series of its own or
/// a view of bars its caller holds for many runs: a search's point, a walk's window) under `params`, the bar lane's
/// resolved configuration, with the strategies [`prepare`] built (the module doc). `detail` is each slot's detail tape
/// (`data.detail_interval`), empty for a run without one.
pub(crate) fn run_on_core(
    profile: &ProfileBacktest,
    params: &StrategyEngineConfig,
    bars: Vec<(String, BarSeriesShared)>,
    detail: &[(String, Vec<Bar>)],
    prepared: CorePrepared,
) -> Result<CoreRun, HarnessError> {
    let events = prepared.events;
    knobs::refuse_unbuilt(params, profile, events)?;
    // read once here; `knobs` refused a word that names none
    let unbuilt =
        |key: &str| RefusalBacktestProfile::RunEventsCoreKey { word: events, key: key.to_string() };
    let venue =
        Venue::from_word(&profile.data.default_venue()).ok_or_else(|| unbuilt("data.venue"))?;
    let word = profile.data.interval.as_str();
    let interval = BarInterval::from_word(word).ok_or_else(|| unbuilt("data.interval"))?;
    let bar_ms = interval_ms(word).ok_or_else(|| unbuilt("data.interval"))?;
    // the tape's word was judged where it loaded (`ProfileData::detail_interval_ms`)
    let detail_interval = match profile.data.detail_interval.as_deref() {
        Some(word) => {
            Some(BarInterval::from_word(word).ok_or_else(|| unbuilt("data.detail_interval"))?)
        }
        None => None,
    };
    let terms = CoreTerms { venue, interval, bar_ms, detail: detail_interval };
    if let [(slot, _)] = bars.as_slice() {
        let (book, fills) = book::paper_book_of(params, venue, slot, &profile.exchange);
        drive(profile, params, &terms, book, vec![fills], bars, detail, prepared)
    } else {
        let mut client = ExecutionClientPaperMulti::new();
        let mut fills = Vec::with_capacity(bars.len());
        for (slot, _) in &bars {
            let (book, captured) = book::paper_book_of(params, venue, slot, &profile.exchange);
            fills.push(captured);
            client.add_book(book);
        }
        drive(profile, params, &terms, client, fills, bars, detail, prepared)
    }
}

/// The run's venue and bar series, read once from the profile's words.
#[derive(Clone, Copy)]
struct CoreTerms {
    venue: Venue,
    interval: BarInterval,
    bar_ms: i64,
    /// The detail tape's interval (`data.detail_interval`), `None` for a run without one.
    detail: Option<BarInterval>,
}

/// [`run_on_core`] over `client`, its books' fill captures `fills` (steps 4 to 8 of the module doc).
fn drive<C: ExecutionClient + SlotBooks>(
    profile: &ProfileBacktest,
    params: &StrategyEngineConfig,
    terms: &CoreTerms,
    client: C,
    fills: Vec<Arc<Mutex<Vec<Fill>>>>,
    bars: Vec<(String, BarSeriesShared)>,
    detail_tapes: &[(String, Vec<Bar>)],
    prepared: CorePrepared,
) -> Result<CoreRun, HarnessError> {
    let CoreTerms { venue, interval, bar_ms, detail } = *terms;
    let slots: Vec<String> = bars.iter().map(|(slot, _)| slot.clone()).collect();
    let first = slots.first().map_or("", String::as_str);
    let interval_word = profile.data.interval.as_str();
    let strategies = prepared.strategies;
    let mounted =
        mounts::mounts_of(profile, venue, interval_word, &slots, strategies, params.warmup)?;
    // the warmup the run gated on, its mounts' largest (`warmup_floor::StrategyWarmupFloor`'s): the record's
    let warmup = mounted.iter().map(|m| m.strategy.warmup()).max().unwrap_or(0);
    // no `[risk]` gate key: no lane armed (`RiskLimits::new` differs only in the unarmed throttle's window)
    let mut limits = params.risk_limits.clone().unwrap_or_default();
    // The open-position limits (RISK-10) are the gate's lane here, as live (`ProfileBacktestRisk::limits` leaves them
    // out of the simulator's gate): a backtest profile's `0` is no limit, and a count past `u16` no limit either.
    let count_limit = |n: usize| (n != 0).then(|| u16::try_from(n).unwrap_or(u16::MAX));
    limits.open_positions_max = count_limit(params.max_open_positions);
    limits.open_long_max = count_limit(params.max_open_long);
    limits.open_short_max = count_limit(params.max_open_short);
    let warnings = ticks::carry_ticks(params, &mut limits, &bars, prepared.events)?;
    // the grid the engine starts with is the run's: nothing admits a symbol in a run on the core
    let lots: Vec<(Symbol, Option<f64>)> = slots
        .iter()
        .map(|slot| {
            let symbol = Symbol::new(slot);
            (symbol, limits.grid_for(symbol).lot_size)
        })
        .collect();
    let account = Account::new(1.0, venue, None, BalanceMode::Delta);
    let mut engine = Engine::new(account, RiskGate::new(limits), client, venue, first);
    engine.set_extra_symbols(slots.iter().skip(1).map(|slot| Symbol::new(slot)).collect());
    // the one refusal of a conversion the core does not carry, raised where its row raises it
    let conversion_refused =
        || -> HarnessError { knobs::CoreUnbuilt::Conversion.refusal(prepared.events).into() };
    // A converting run (decision 0243): the account told it books in dollars, every slot a pair books declared quoted
    // in that pair's currency (its fx book is born there), and only THEN its one window, twice the pairs' interval
    // (`knobs` refused pairs of two): the window of an account with no fx book is refused, never dropped.
    if let Some(pair) = params.conversions.first() {
        engine.set_account_currency("USD").map_err(|_| conversion_refused())?;
        for series in &params.conversions {
            for slot in slots.iter().filter(|slot| series.symbols.contains(*slot)) {
                let symbol = Symbol::new(slot);
                let base = engine.account.contract_value_of_key(symbol);
                let quote = engine.quote_asset;
                (engine.account.declare_quoted(symbol, series.quote_currency, base, quote))
                    .map_err(|_| conversion_refused())?;
            }
        }
        let window = pair.interval_ms.saturating_mul(2);
        engine.account.set_quote_rate_ttl_ms(window).map_err(|_| conversion_refused())?;
        engine.sync_valuation_slots();
    }
    let count = mounted.len();
    let mount_ids: Vec<MountId> = mounted.iter().map(mounts::mount_id).collect();
    let mount_fills_at_close: HashSet<MountId> = match params.in_bar.fill_at_close {
        true => mount_ids.iter().copied().collect(),
        false => HashSet::new(),
    };
    let calendars: Vec<(Symbol, vike_venues::SessionCalendar)> = (profile.kept)
        .calendars(&profile.data.resolved_series())
        .into_iter()
        .map(|(slot, calendar)| (Symbol::new(&slot), calendar))
        .collect();
    let mut mounted = mounted.into_iter();
    let config = CoreConfig {
        seed_cash: profile.account.initial_capital,
        strategy: mounted.next(),
        extra_mounts: mounted.collect(),
        mount_fills_at_close,
        // a reduce-only order rests while flat, judged at its fill (`in_bar.reduce_only_at_fill`, backtest-only)
        rests_reduce_only_while_flat: params.in_bar.reduce_only_at_fill,
        account_rules: profile.risk.account_rules(),
        // each slot's market, as a live mount's kept row answers it: its strategy's market day, its closed hours
        series_calendar: (!calendars.is_empty()).then(|| {
            Box::new(move |key: SeriesKey| {
                calendars.iter().find(|(s, _)| *s == key.instrument.symbol).map(|(_, c)| *c)
            })
                as Box<dyn FnMut(SeriesKey) -> Option<vike_venues::SessionCalendar> + Send>
        }),
        // the margin call `risk.maint_margin` arms, the live watchdog's (`knobs` refuses the backtest's own two modes);
        // the drawdown latch is off, no backtest key arms it
        margin_call: profile.risk.maint_margin_call(),
        max_drawdown: None,
        // `run.attach_funding`: each slot's stored schedule is charged by the core (`CoreStepper::funding`, below)
        charge_paper_funding: !params.funding_schedule.is_empty(),
        ..CoreConfig::default()
    };
    let start_ms = bars.iter().filter_map(|(_, b)| b.first()).map(|b| b.timestamp).min();
    let mut core = CoreStepper::new(engine, Vec::new(), config, start_ms.unwrap_or(0));
    // `run.decide = "simultaneous"`: the cross-section ranked by name, once, here (the core compares no text)
    if params.decide.is_simultaneous() {
        let order = params.decide.cross_section_order(&slots);
        let keys: Vec<InstrumentKey> =
            order.iter().map(|&at| InstrumentKey::new(venue, &slots[at])).collect();
        core.cross_section(&keys);
    }
    // each pair's rates, admitted inside the core's loop at each moment's open (`CoreStepper::conversion`)
    for series in &params.conversions {
        core.conversion(series.clone());
    }
    let mut held = Vec::with_capacity(bars.len());
    let mut ids: Vec<SeriesId> = Vec::with_capacity(bars.len());
    for (slot, view) in bars {
        // tagged here, as the simulator tags its views (`BarSeriesShared::tagged`: a search's tagged view kept as it
        // is, a series of its own tagged in place), then one buffer (`BarSeriesShared::into_buffers`: a whole view
        // moved, a narrower one copied once), so the copy the record keeps is the one the core read. No trade-count
        // view reaches here: `knobs` refuses its interval.
        let (series, _) = view.tagged(&slot).into_buffers();
        let key = SeriesKey { instrument: InstrumentKey::new(venue, &slot), interval };
        ids.push(core.series(key, Arc::clone(&series)));
        held.push((slot, series));
    }
    // each slot's detail tape filed beside its bars, as a live core files a shorter series of a symbol: its bars judge
    // the slot's book, and the run steps at either's closes
    if let Some(detail) = detail {
        for (slot, tape) in detail_tapes {
            let stamp = Symbol::new(slot);
            let mut tape = tape.clone();
            tape.iter_mut().for_each(|b| {
                b.symbol.get_or_insert(stamp);
            });
            let key = SeriesKey { instrument: InstrumentKey::new(venue, slot), interval: detail };
            ids.push(core.series(key, Arc::new(tape)));
        }
    }
    // `run.attach_funding`: each slot's settlements before its last close, filed for the core to charge
    // (`CoreStepper::funding`); one at or past it falls after the run's last step
    for (slot, points) in &params.funding_schedule {
        let Some((_, series)) = held.iter().find(|(s, _)| s == slot) else { continue };
        let Some(end) = series.last().map(|b| b.timestamp.saturating_add(bar_ms)) else { continue };
        let kept = points.iter().filter(|p| p.timestamp_ms < end).copied().collect();
        core.funding(Symbol::new(slot), Arc::new(kept));
    }
    let mut sampler = CoreSampler::new(&held, &fills, &lots, bar_ms, detail.is_some());
    core.run_sampled(&ids, &mut sampler);
    while let Some(due) = core.next_deadline().filter(|&due| due < i64::MAX) {
        core.at(due);
        core.boundary();
    }
    // every mount hears `on_stop`, as the simulator ends its run
    let dropped_at_end = core.stop_mounts();
    if let Some(why) = core.fault() {
        return Err(RefusalBacktestProfile::RunEventsCoreFault { why }.into());
    }
    // a rate its engine refused (a jump past its cap, a close already stale when it arrived) left some moment booked at
    // another rate than its pair's: the run is refused, never reported
    if !core.quote_rate_refusals().is_empty() {
        return Err(conversion_refused());
    }
    let closed = (0..count).map(|i| core.closed_ledger(i).cloned()).collect();
    // read at the run's end, as the simulator reads its own (a mount out of its slot faulted the core: refused above)
    let mut failures = StrategyFailures::default();
    for mount in 0..count {
        if let Some(own) = core.failures(mount) {
            failures.merge(&own);
        }
    }
    let (rejections, rejections_total) = (core.rejections().to_vec(), core.rejections_total());
    let snapshot = core.finish();
    let mut fills: Vec<Fill> = fills
        .iter()
        .flat_map(|f| std::mem::take(&mut *f.lock().unwrap_or_else(PoisonError::into_inner)))
        .collect();
    fills.sort_by_key(|f| f.timestamp);
    let samples = sampler.samples;
    let closed_terms = params.closed_trades;
    Ok(CoreRun {
        snapshot,
        fills,
        closed,
        failures,
        rejections,
        rejections_total,
        dropped_at_end,
        warnings,
        closed_terms,
        mount_ids,
        venue,
        samples,
        bars: held,
        bar_ms,
        lots,
        warmup,
    })
}

/// The fills each slot's book has made, read off the run's client without the book's capture lock: what
/// [`CoreSampler`] asks a step before it locks a slot's capture, so a step whose books made no fill takes no lock.
trait SlotBooks {
    /// How many fills the book of `symbol` has made (`ExecutionClientPaper::fills_made`); `None` for a symbol the
    /// client holds no book of, whose capture is read every step.
    fn fills_made(&self, symbol: Symbol) -> Option<u64>;
}

/// A run of one slot: its one book.
impl SlotBooks for ExecutionClientPaper {
    #[inline]
    fn fills_made(&self, _symbol: Symbol) -> Option<u64> {
        Some(ExecutionClientPaper::fills_made(self))
    }
}

/// A run of several slots: each slot's book, by its symbol.
impl SlotBooks for ExecutionClientPaperMulti {
    #[inline]
    fn fills_made(&self, symbol: Symbol) -> Option<u64> {
        self.book(symbol).map(ExecutionClientPaper::fills_made)
    }
}

/// The run's [`StepSink`]: after each step that closes a bar of the slots (a run beside a detail tape steps at the
/// tape's closes too), its close, the account's equity and each slot's PnL ([`CoreSamples::per_symbol`]). A step
/// told again at the same close (one a panic cut short, which the
/// core folds again: `vike_core::history::StepSink`'s doc) replaces the one kept for it. Cold beside the fold: the
/// equity walk the publish makes, and for the slots' curves the fills each slot's book made since the last step,
/// its capture locked only when its book made one ([`SlotBooks`]); a step allocates nothing.
struct CoreSampler<'a> {
    samples: CoreSamples,
    /// Each slot, in filing order ([`SlotFold`]).
    slots: Vec<SlotFold<'a>>,
    bar_ms: i64,
    /// Whether the run steps at a detail tape's closes too, which close no bar of the slots and keep no point.
    detail: bool,
}

/// One slot as the sampler reads it: its handle and bars, to find its close at a step, its book's fill capture, and
/// its position folded from those fills as the account folds them (`vike_model::compute_fill_value`, put on the slot's
/// `lot`: `vike_execution::Account`'s law): one weighted-average position, never lot by lot, so the slot answers in
/// the form the core's equity does.
struct SlotFold<'a> {
    symbol: Symbol,
    bars: &'a [Bar],
    /// How many of `bars` open by the last step's open: a cursor, as the steps' closes never decrease (a step told
    /// again has the same close) and the bars' opens strictly increase (`CoreStepper::series`).
    opened: usize,
    fills: &'a Mutex<Vec<Fill>>,
    /// The slot's lot in the core's grid ([`CoreRun::lots`]).
    lot: Option<f64>,
    /// How many of the book's fills are folded in.
    seen: usize,
    /// How many fills the book had made ([`SlotBooks::fills_made`]) when its capture was last read.
    made: u64,
    size: f64,
    average_price: f64,
    /// The closed portions' PnL before commission so far.
    realized: f64,
}

impl<'a> CoreSampler<'a> {
    fn new(
        held: &'a [(String, Arc<Vec<Bar>>)],
        fills: &'a [Arc<Mutex<Vec<Fill>>>],
        lots: &[(Symbol, Option<f64>)],
        bar_ms: i64,
        detail: bool,
    ) -> Self {
        // A step a bar open of the run, so the longest series' count is every step of a run of one slot, or of slots
        // on one clock: room made once, never by doubling (three copies of a long run's curves, megabytes each).
        let steps = held.iter().map(|(_, bars)| bars.len()).max().unwrap_or(0);
        let per_symbol =
            held.iter().map(|(slot, _)| (slot.clone(), Vec::with_capacity(steps))).collect();
        let slots =
            held.iter().zip(fills).zip(lots).map(|(((slot, bars), fills), &(_, lot))| SlotFold {
                symbol: Symbol::new(slot),
                bars: bars.as_slice(),
                opened: 0,
                fills: fills.as_ref(),
                lot,
                seen: 0,
                made: 0,
                size: 0.0,
                average_price: 0.0,
                realized: 0.0,
            });
        CoreSampler {
            samples: CoreSamples {
                ts: Vec::with_capacity(steps),
                equity: Vec::with_capacity(steps),
                per_symbol,
            },
            slots: slots.collect(),
            bar_ms,
            detail,
        }
    }

    /// Whether the step closing at `ts` closes a bar of some slot: its next bar past the last kept step's (the
    /// cursors' bar) ends there.
    fn closes_a_bar(&self, ts: i64) -> bool {
        let ends_here = |b: &Bar| b.timestamp.saturating_add(self.bar_ms) == ts;
        self.slots.iter().any(|fold| fold.bars.get(fold.opened).is_some_and(ends_here))
    }

    /// Each slot's PnL at the step closing at `ts`: the fills its book made since the last step folded in, its closed
    /// portions' PnL and its position valued at the slot's last close by this step (a slot with no bar at the step
    /// keeps its last price), each as the core's equity books and values them (`vike_execution::Engine::resolved_equity`).
    fn per_symbol<C: ExecutionClient + SlotBooks>(&mut self, ts: i64, read: &CoreRead<'_, C>) {
        let engine = read.engine(0);
        let (account, bar_ms) = (&engine.account, self.bar_ms);
        for (fold, (_, curve)) in self.slots.iter_mut().zip(&mut self.samples.per_symbol) {
            let (value, bars) = (account.contract_value_of_key(fold.symbol), fold.bars);
            // the capture grew only where its book made a fill since the last read, so only there is it locked (a lock
            // and an unlock a step and slot: ~26 instructions a bar of a one-slot run)
            let made = engine.client.fills_made(fold.symbol);
            if made.is_none_or(|made| made != fold.made) {
                let fills = fold.fills.lock().unwrap_or_else(PoisonError::into_inner);
                for fill in &fills[fold.seen..] {
                    let mut out = vike_model::compute_fill_value(
                        fold.size,
                        fold.average_price,
                        fill.side,
                        fill.size,
                        fill.price,
                        value,
                    );
                    out.on_lot(fold.lot);
                    (fold.size, fold.average_price) = (out.new_size, out.new_average_price);
                    if out.closing_qty > 0.0 {
                        fold.realized += out.realized_pnl;
                    }
                }
                fold.seen = fills.len();
                fold.made = made.unwrap_or(fold.made);
            }
            // the slot's last bar by this step: its cursor moved on, never a search over the series (a search a step
            // grew with the run: EURUSD 1h, 74 385 bars, ~190 instructions a bar)
            while bars.get(fold.opened).is_some_and(|b| b.timestamp <= ts - bar_ms) {
                fold.opened += 1;
            }
            let open = fold.opened.checked_sub(1).map_or(0.0, |at| {
                let px = bars[at].close;
                value.in_settle(value.unrealized_pnl(fold.average_price, px, fold.size), px)
            });
            curve.push(fold.realized + open);
        }
    }
}

impl<C: ExecutionClient + SlotBooks> StepSink<C> for CoreSampler<'_> {
    fn step(&mut self, ts: i64, read: CoreRead<'_, C>) {
        let again = self.samples.ts.last() == Some(&ts);
        if self.detail && !again && !self.closes_a_bar(ts) {
            return;
        }
        if again {
            self.samples.ts.pop();
            self.samples.equity.pop();
            self.samples.per_symbol.iter_mut().for_each(|(_, curve)| {
                curve.pop();
            });
        }
        let engine = read.engine(0);
        self.samples.ts.push(ts);
        self.samples.equity.push(engine.resolved_equity(engine.equity_seed, &engine.price_config));
        self.per_symbol(ts, &read);
    }
}
