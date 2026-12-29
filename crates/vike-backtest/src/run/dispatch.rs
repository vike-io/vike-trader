//! `run_backtest` — the harness run dispatcher: loads a [`super::profile::ProfileBacktest`]'s
//! data slice from an `Arc<dyn HistoryStore>` (any backend: the datahub client in prod, `HistoryStoreMemory`
//! in tests) and runs the resolved strategy in bar-mode
//! (`StrategyEngine`) or tick-mode (`replay_ticks`), depending on `profile.data.kind`.
//!
//! The two modes wire `StrategyEngineConfig.properties` (the `snap_to_properties` instrument grid: each series'
//! KEPT row's, the list's NOW, decision 0337; `KeptRows::grid_source`) DIFFERENTLY, and that difference is
//! load-bearing:
//! - Bar mode never goes through `replay_ticks`, so nothing else would wire `params.properties` —
//!   this function sets it directly when `profile.exchange.snap_to_properties` is on.
//! - Tick mode hands `snap_to_properties` straight through to `TickReplayConfig`; `replay_ticks`
//!   itself sets `params.properties` in that case (see `run::tick_replay::replay_ticks`). Setting it here
//!   too would be redundant, so tick mode leaves `StrategyEngineConfig.properties` untouched.
//!
//! A run under `run.attach_dated_ticks` that does NOT snap reads the dated record for the strategy's tick alone
//! (`StrategyEngineConfig.dated_ticks`, the owner's precedence of 2026-11-19): both sites wire it the same
//! way, through `dated_ticks`, and a failed read refuses the run as a snapping run's does. Without the key no site
//! wires it and no properties record is read (the owner's ruling of 2026-12-28): the tick is `[risk]`'s, else the
//! current kept row's.
//!
//! Both modes load the profile's RESOLVED series (`ProfileData::resolved_series`), so a cross-venue
//! `[[data.series]]` slice and the frozen single-venue `venue` + `symbols` pair take the same
//! code path — the latter is just the former's whole-lane expansion (port backlog G4). The
//! opt-in `[exchange.resolution]` settlement source (G6) and the strategy's commission and slippage (`super::costs`) are
//! built once, here, and handed to `StrategyEngineConfig` for both modes.
//!
//! ⚠ Resolution and the costs are named above because they are BUILT here rather than copied across —
//! **they are not a roster of the run sections this file wires, and nothing in this header
//! is.** Every field of the run sections' structs reaches `StrategyEngineConfig` at one or both of the two construction
//! sites below; the authority for that set is the section structs' own field lists (`vike_model::ProfileExchange` and its siblings), and
//! `crates/vike-backtest/tests/engine_cfg_reaches_the_engine.rs` is what holds the two sites to it. A
//! prose list here would rot the way the one on `bar_engine_params` did (16 fields short inside
//! one branch), so this file keeps none.
//!
//! ⚠ **`StrategyEngineConfig` is not fed by the run sections ALONE, and that gate cannot see the other feeder.**
//! Two `[data]` keys reach it here: `data.warmup` becomes `StrategyEngineConfig::warmup` at both
//! construction sites (the warm-up FLOOR — it is a statement about how much HISTORY the slice must
//! spend before the first tradeable event, so it lives with the slice), and `data.detail_interval`
//! becomes `StrategyEngineConfig::granular_by_symbol` through [`load_profile_detail_bars`] in
//! `run_backtest`'s bar arm. Both are named because a reader auditing "what configures the engine"
//! would otherwise check the section structs and the gate above and conclude the set was complete — it is
//! not, and nothing mechanical holds these two. Read `super::profile::ProfileData` for their rules.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use vike_backtesthub_client::job::RunPhasesWire;
use vike_core::LiveBroker;
use vike_data::HistoryStore;
use vike_marketdata::Bar;
use vike_model::run_request::engine::RunEngine;
use vike_model::{Clock, Commission, Fill, OrderBroker, RiskLimits, StoreKindId, Strategy};

use super::profile::ProfileBacktest;
use super::profile::{
    EventsDoor, EventsEngine, checked_margin_call, fill_model_kind, in_bar_rules, queue_model_kind,
    quotes_maker, refuse_unbuilt_events, resolution_build,
};
use crate::HarnessError;
use crate::run::data_notes::NoteBacktestData;
use crate::run::refusals::RefusalBacktestProfile;
use crate::run::tick_replay::tapes::TickTapes;
use crate::run::tick_replay::{TickReplayConfig, prepare_walk, replay_ticks_kept};
use vike_analytics::TradingRecord;
use vike_marketdata::FundingRatePoint;
use vike_model::run_request::replay::ReplayKind;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};
use vike_trade_ledger::{DEFAULT_RISK_FREE_RATE, TradeClosedLedgerOptions, TradeClosedTerms};

// Where the bars come from (`data.source`/`data.file`): the per-series read both bar loaders make.
pub(super) mod bar_source;
pub(crate) use bar_source::{load_series_bars, source_label};
// A search's bars, loaded once and shared by its points.
mod bar_tapes;
pub(crate) use bar_tapes::BarTapes;
// The benchmark a bar run's report compares it against (`report.benchmark`), read off the run's own bars.
mod benchmark;
// A slot's dated ticks over the run, read by one scan (`dated_ticks`).
mod dated_ticks_window;
use dated_ticks_window::DatedTicksWindow;
mod funding;
pub(crate) use funding::attaches_funding;
// A `[[mounts]]` portfolio's run: its mounted engine and each mount's row of the record.
pub(super) mod mounts;
// `[data.options]`: the option legs a tick run trades, read from a stored chain.
mod options;
pub use funding::{FundingAccrual, names_a_perpetual};

/// The engine's funding schedule a load produced, one entry per series with stored funding
/// (`vike_simulator::StrategyEngineConfig::funding_schedule`'s shape, each list shared by every engine it
/// is handed to). EMPTY when nothing attached funding.
pub type FundingSchedule = Vec<(String, Arc<Vec<FundingRatePoint>>)>;

/// What [`load_profile_bars`] answers: the bars of each resolved series, the funding schedule
/// that came with them, and a trade-count run's closes ([`BarCloses`]).
pub type RunBars = (Vec<(String, Vec<Bar>)>, FundingSchedule, BarCloses);

/// A trade-count run's (`"60t"`, decision 0315) bar closes, index for index with its ONE series' bars; `None` for a
/// run of time bars, whose close is each bar's open plus the interval.
pub type BarCloses = Option<Vec<i64>>;

/// The run's series as the engine holds them: a trade-count run's one series carries its closes beside its bars
/// (`vike_marketdata::BarSeriesShared::counted`), every other series is its bars alone.
pub(crate) fn held_series(
    series: Vec<(String, Vec<Bar>)>,
    mut closes: BarCloses,
) -> Vec<(String, vike_marketdata::BarSeriesShared)> {
    series
        .into_iter()
        .map(|(slot, bars)| match closes.take() {
            Some(closes) => (slot, vike_marketdata::BarSeriesShared::counted(bars, closes)),
            None => (slot, bars.into()),
        })
        .collect()
}

/// What `attach_funding_series` answers for one series with stored funding: its charges and the
/// report lines naming any hole in it.
type FundingRateSeries = (Vec<FundingRatePoint>, Vec<vike_analytics::record::DataWarning>);

/// The error a run whose stop flag was set ends with ([`stop_if_cancelled`]). A caller that set the
/// flag discards it — the backtesthub answers its own `cancelled: …` sentence instead.
const CANCELLED_RUN: &str = "cancelled: the run was stopped before it finished";

/// Is `cancel` armed AND set? **The one spelling of the stop-flag check** every cancellable harness
/// path runs — the run dispatcher here, both walk-forward drivers and both point evaluators: one
/// relaxed atomic load when a flag is armed, nothing when none is, never an allocation or a syscall.
///
/// `Relaxed` is enough: the flag orders nothing else, and a set flag seen one point late costs one
/// point.
pub fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

/// The error a stopped run returns — for a path that noticed the flag somewhere it could not
/// return (a walk-forward window closure) and raises it afterwards.
pub(crate) fn cancelled_run() -> HarnessError {
    HarnessError::Data(CANCELLED_RUN.to_string())
}

/// `Err(`[`cancelled_run`]`)` once [`is_cancelled`] answers `true`, so a stage boundary in a
/// fallible path is one `?`.
pub(crate) fn stop_if_cancelled(cancel: Option<&AtomicBool>) -> Result<(), HarnessError> {
    if is_cancelled(cancel) {
        return Err(cancelled_run());
    }
    Ok(())
}

/// The pre-trade `RiskLimits` this profile's `[risk]` gate keys describe — `None` EXACTLY when it states
/// none of them, so such a profile maps to a `None` `StrategyEngineConfig.risk_limits` byte-identically
/// (`OrderBrokerSimulator::build_risk_gate`'s `(None, None) => None` arm never mounts a gate). `Some`
/// delegates to [`vike_model::ProfileRisk::to_risk_limits`] — the SAME compile-checked converter
/// paper/live use, so a limit proven in a backtest run carries unchanged into those modes. Shared
/// by both the bar-mode and tick-mode `StrategyEngineConfig` construction below (one mapping, not two).
///
/// `None` under `run.clamp_to_leverage` too: the clamp builds no gate and reads `[risk] leverage_max` as
/// its own figure (`StrategyEngineConfig::leverage`, both sites), what a clamped run handed the engine
/// when the figure was `engine.leverage` (decision 0325).
fn risk_limits_for(profile: &ProfileBacktest) -> Option<RiskLimits> {
    if profile.run.clamp_to_leverage {
        return None;
    }
    profile.risk.limits().map(|r| r.to_risk_limits())
}

/// The BAR-mode [`StrategyEngineConfig`] a profile describes, built in one place.
///
/// ⚠ This doc used to enumerate that surface — "`cash`/`commission_rate`/the `fee` SCHEDULE/`slippage`/
/// `[risk]`/`[exchange.resolution]`/the impact table/`snap_to_properties`" — and call the list "the
/// whole `[engine]` surface the bar lane honors". It was sixteen fields short by the end of the
/// branch that added them, and any list written here rots the same way. **The authority is
/// the section structs' own field sets (`vike_model::ProfileExchange` and its siblings)**, and
/// `crates/vike-backtest/tests/engine_cfg_reaches_the_engine.rs` is what holds this function and its
/// tick-arm twin to it: every declared field must be read at BOTH sites unless a row in that file
/// states why one site (or both) is correct. Read the struct, not this paragraph.
///
/// Extracted from [`run_backtest`]'s bar arm (a pure code move) so the walk-forward runner
/// ([`crate::walkforward::runner::run_walkforward`]) gets IDENTICAL engine params instead of
/// re-deriving its own — the divergent-default bug shape this workspace keeps paying for. It is a
/// FACTORY, not a cached value, because [`StrategyEngineConfig`] is not `Clone` (it can carry a
/// `Box<dyn PositionSizer>` and a properties closure), and the walk-forward runner needs a fresh
/// one per OOS window.
///
/// `properties_error` is what `dated_ticks` keeps a failed lookup in, in a run under `run.attach_dated_ticks` that
/// does not snap: a caller that RUNS these params passes the result through [`refuse_after_failed_properties`]. A
/// snapping run's grid is its kept rows' (`KeptRows::grid_source`), which reads no store, and a venue's symbol its
/// kept list holds no row of refuses it here.
///
/// `costs` is the run's commission and slippage (`super::costs`), read off the strategy the caller
/// built for the run (`super::costs::costs_of_built`), so a door whose builder hands out its strategy
/// once (the strategy labs') is not asked for a second one here.
pub(crate) fn bar_engine_params(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    properties_error: &Arc<OnceLock<String>>,
    costs: &vike_model::Costs,
) -> Result<StrategyEngineConfig, HarnessError> {
    let venue = profile.data.default_venue();
    let series = profile.data.resolved_series();
    // The run's SLOTS: a series naming its account is the leg `SYMBOL@account` (decision 0293).
    let symbols: Vec<String> = series.iter().map(|s| s.leg_name()).collect();

    // The run's commission and slippage: the strategy's params, else what it states (`super::costs`), else each
    // symbol's venue table by its kept row (`KeptRows::commissions`, the owner's law of 2026-12-25), else none. The
    // tick arm reads the same.
    let (commission_rate, commission_schedule) = costs.commission.engine_commission();
    let commission_underlyings = commission_underlyings_for_run(commission_schedule, &series)?;
    // Opt-in binary-resolution settlement (G6). Built here (not in `validate`) because it reads
    // the winners sidecar relative to the profile's own directory and cross-checks the run's
    // actual symbols.
    let resolution = profile
        .exchange
        .resolution
        .as_ref()
        .map(|r| resolution_build(r, profile.base_dir.as_deref(), &symbols))
        .transpose()?;
    let (resolution, resolution_end_timestamp) = match resolution {
        Some((src, end)) => (Some(src), end),
        None => (None, None),
    };
    // `[run.sizer]` sizes no order a strategy file places: refused as the run starts (`refuse_run_sizer`), so the
    // engine keeps `StrategyEngine::new`'s own `PositionSizerPassThrough`.
    refuse_run_sizer(profile)?;
    let sizer = None;
    // The ONE slippage model as the engine's three fields (`slippage_terms`; `None` = none).
    let slip = slippage_terms(costs)?;
    // The opt-in margin call (`[risk.margin_call]`); `validate` refused a bad number and the tick lane.
    let shortfall_cover = profile.risk.margin_call.map(checked_margin_call).transpose()?;
    // The in-bar rules with the strategy file's `fill` (`in_bar_rules`; every lane takes it).
    let (in_bar, _) = in_bar_rules(profile.exchange.in_bar, profile.law_strategy());

    // `default_venue` is the venue the engine asks its grid under, so it is set when snapping alone; a run
    // that does not snap keeps the venue-less session and emulation reads it always had. A bar carries its
    // bare symbol either way (the owner's Q1 of 2026-12-02).
    let mut params = StrategyEngineConfig {
        cash: profile.account.initial_capital,
        // The ledger currency the profile states (a label, `StrategyEngineConfig::account_currency`): the tick
        // replay's guard reads the SAME ledger the run was admitted under.
        account_currency: profile.account.account_currency.clone(),
        commission_rate,
        commission_schedule,
        // Asked HERE, of the run's own commission: past this line it is a bare schedule that cannot say who
        // stated it. A money amount is the account's money, so a converted symbol books it as stated.
        commission_in_account_currency: costs.commission.is_in_account_currency(),
        commission_underlyings,
        // Each symbol's venue table by its kept row where the run states no commission (`KeptRows::commissions`).
        fee_schedules: profile.kept.commissions(costs, &series),
        // ...and the rows whose money amount is the ledger's (ibkr's FX minimum, dollars): refused here when it is
        // neither the ledger's nor the quote's (`KeptRows::commissions_in_account_currency`).
        commission_schedules_in_account_currency: profile.kept.commissions_in_account_currency(
            costs,
            &series,
            profile.account.account_currency.as_deref(),
        )?,
        slippage: slip.fraction,
        slippage_amount: slip.amount,
        default_venue: profile.exchange.snap_to_properties.then(|| venue.clone()),
        resolution,
        resolution_end_timestamp,
        // Optional pre-trade RiskGate limits (runprofile-wiring-step2): the SAME
        // `[risk]` → `RiskLimits` converter paper/live use. Absent `[risk]` ⇒ `None` ⇒
        // `OrderBrokerSimulator::build_risk_gate` never mounts a gate — byte-identical to before this
        // field existed. `validate` already refused a profile that sets
        // `orders_per_window_max` (meaningless wall-clock throttle in sim time), so no
        // further filtering is needed here.
        risk_limits: risk_limits_for(profile),
        // The tick a strategy reads where `[risk]` states none (nor, under `run.attach_dated_ticks`, a dated record):
        // the current kept row's (`KeptRows::ticks`).
        kept_ticks: profile.kept.ticks(&series),
        // Each symbol's market day, its frames' cut (`KeptRows::market_days`, decision 0329).
        market_days: profile.kept.market_days(&series),
        // ...and the dated record a run under `run.attach_dated_ticks` that does not snap reads for that tick alone
        // (`dated_ticks`; none without the key).
        dated_ticks: dated_ticks(profile, store, &series, properties_error),
        timeframes: profile.run.timeframes.clone(),
        cash_gate: profile.exchange.cash_gate,
        // The in-bar fill rules (`ProfileExchange::in_bar`): absent ⇒ every rule off, byte-identical,
        // but for the strategy file's `fill = "close"` (`in_bar_rules`).
        in_bar,
        // The law a tagged plain limit fills by (`ProfileExchange::quotes`): absent ⇒ the file's header.
        quotes_maker: quotes_maker(profile.exchange.quotes, profile.law_strategy()).0,
        // Closed-trade accounting (`ProfileReport::closed_trades`): the report's block, nothing else.
        closed_trades: profile.report.closed_trades_statistics.then(|| TradeClosedTerms {
            options: TradeClosedLedgerOptions {
                whole_entry_commission: profile.report.whole_entry_commission,
            },
            risk_free_rate: profile.report.risk_free_rate.unwrap_or(DEFAULT_RISK_FREE_RATE),
        }),
        // WHEN the cross-section is decided (`vike_model::run_request::decide::DecideMode`).
        // `"simultaneous"` IMPLIES `cash_gate`, and the engine reads the disjunction — so this
        // line can turn the gated admission phase on without the older flag being set, which is
        // deliberate: an allocator is what a cross-section is ordered IN. `refusals` has already
        // refused the three combinations that would make the mode a claim it cannot meet (tick
        // lane, an armed pre-trade gate, a detail tape).
        decide: super::profile::decide_mode(profile.run.decide.as_deref())?,
        maint_margin: profile.risk.maint_margin,
        liquidation_buffer: profile.risk.liquidation_buffer,
        venue_style_liquidation: profile.risk.venue_style_liquidation,
        shortfall_cover,
        volume_limit: profile.exchange.volume_limit,
        max_open_positions: profile.risk.open_positions_max,
        max_open_long: profile.risk.open_long_max,
        max_open_short: profile.risk.open_short_max,
        multiplier: profile.account.multiplier,
        multipliers: profile.account.multipliers.iter().map(|(k, v)| (k.clone(), *v)).collect(),
        // A coin ledger's contract values, or its refusal (`profile_run_ledger_coin`); empty otherwise.
        contract_values: crate::run::tick_replay::with_leg_contract_values(
            profile_run_ledger_coin(profile)?.map(|c| c.values).unwrap_or_default(),
            &series,
        ),
        // ...and which of them count their candles' volume in the coin (`coin_volume`).
        coin_volume: coin_volume(profile, ReplayKind::Bar, slip.impact.is_some())?,
        // `account.margin_mode = "Cash"`: a spot account, every symbol judged by the spot law; absent: every
        // spot pair by its name (the spot rule); "Cross" written out: none, the old margin account.
        cash_symbols: super::profile::cash_symbols(profile.account.margin_mode, &series)?,
        leverage: profile.risk.leverage_max.filter(|_| profile.run.clamp_to_leverage),
        clamp_to_leverage: profile.run.clamp_to_leverage,
        // A portfolio's figure is each mount's default cap (`MountBudget::max_leverage`), never one
        // over the sum of every mount, so the run-wide cap is off there.
        max_mount_leverage: profile.risk.mount_leverage_max.filter(|_| !profile.is_portfolio()),
        // The account's trading-status schedule and the policy that answers its changes
        // (`[[trading_status]]`, `not_active_policy`): absent, always active, byte-identical.
        trading_status: profile.trading_status_points()?,
        not_active_policy: profile.not_active_policy.unwrap_or_default(),
        settlement_period_ms: profile.account.settlement_period_ms,
        session_gate: profile.exchange.session_gate,
        sizer,
        // See `ProfileExchange::emulator_release_stops`'s doc: the harness default is `false` (matching
        // `StrategyEngineConfig::default()`), and this is one of the two construction sites that must
        // assign it for a profile's explicit `true` to reach the engine.
        emulator_release_stops: profile.exchange.emulator_release_stops,
        // The declared warm-up FLOOR (`data.warmup`). `None` leaves the gate at exactly
        // `Strategy::warmup()`, byte-identical; `Some(n)` raises it and can never lower it (see
        // `StrategyEngineConfig::warmup`). Resolved through `ProfileData::warmup_steps`, which is also where
        // the refusals live — so a `"3mo"` or a duration over an unparseable `data.interval`
        // fails HERE rather than being silently rounded to something.
        //
        // ⚠ It is assigned at this site, which `run_backtest_over_bars` shares, so a walk-forward
        // window warms up per window — the right answer: each OOS window is a fresh engine over a
        // fresh slice, and its indicators are as cold at its first bar as the run's were at the
        // range start.
        warmup: profile.data.warmup_steps()?,
        ..Default::default()
    };
    if profile.exchange.snap_to_properties {
        params.properties = Some(profile.kept.grid_source(&series).map_err(HarnessError::Data)?);
    }
    // The `market_impact` model. Any other model leaves `params.impact` `None` and its window at
    // the default, as a profile with no impact always did. The tick arm assigns the SAME terms.
    if let Some((model, window)) = slip.impact {
        params.impact = Some(model);
        params.impact_window = window;
    }
    Ok(params)
}

/// `Err` when a run's `properties_as_of` failed (`dated_ticks`' read of the tick a strategy reads): the result it
/// would have reported holds orders placed on a tick nobody could read.
pub(crate) fn refuse_after_failed_properties(
    properties_error: &OnceLock<String>,
) -> Result<(), HarnessError> {
    properties_error.get().map_or(Ok(()), |why| Err(HarnessError::Data(why.clone())))
}

/// The dated properties record's tick a STRATEGY reads in a run under `run.attach_dated_ticks` that does not snap
/// (`vike_simulator::StrategyEngineConfig::dated_ticks`, the owner's precedence of 2026-11-19 under that key: `[risk]`,
/// this, the kept row, none), each of `series`' slots under its own venue and symbol. A slot's first ask reads its
/// records once, from that ask to the profile's end ([`DatedTicksWindow`]), and every ask inside that window is
/// answered from them; an ask outside it, or every ask of a store that does not serve the scan, asks
/// `properties_as_of`. Nothing else of the record is read, so the gate and the fills keep the grid they had. A store
/// that holds no properties (`HistoryStoreError::Unsupported`: a CSV or synthetic store) answers no record; any other
/// failure is kept in `properties_error`, which refuses the run ([`refuse_after_failed_properties`]).
///
/// `None`, and no store asked, without the key (the owner's ruling of 2026-12-28: a run's tick is `[risk]`'s, else
/// the current kept row's, on both engines) and under `exchange.snap_to_properties`, whose gate answers its kept
/// row's tick.
#[expect(clippy::type_complexity)] // mirrors the `StrategyEngineConfig.dated_ticks` field type
fn dated_ticks(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    series: &[crate::run::tick_replay::ProfileDataSeries],
    properties_error: &Arc<OnceLock<String>>,
) -> Option<Arc<dyn Fn(&str, i64) -> Option<f64> + Send + Sync>> {
    if !profile.run.attach_dated_ticks || profile.exchange.snap_to_properties {
        return None;
    }
    // Typed once: a venue word no origin spells holds no record, as the store answered it before. Each slot's window
    // is read at its first ask.
    let slots: std::collections::HashMap<_, _> = series
        .iter()
        .filter_map(|s| {
            let origin = vike_model::SeriesOrigin::of_kind(StoreKindId::Properties, &s.venue)?;
            let window: OnceLock<Option<DatedTicksWindow>> = OnceLock::new();
            Some((s.leg_name(), (origin, s.symbol.clone(), window)))
        })
        .collect();
    // The window's end: the profile's (an open end reads to the series' end), never "now", so a saved run's reads
    // stay witnessed (the backtesthub's sandbox witness keeps no read that reaches today).
    let end = profile.range().ok().and_then(|range| range.end);
    let (store, error) = (Arc::clone(store), Arc::clone(properties_error));
    Some(Arc::new(move |slot: &str, ts: i64| {
        let (venue, symbol, window) = slots.get(slot).filter(|_| error.get().is_none())?;
        let refuse = |e: vike_data::HistoryStoreError| {
            error.get_or_init(|| {
                format!(
                    "the instrument properties of {venue} {symbol} at {ts} could not be read ({e}). \
                     That lookup is the tick the strategy reads before the current instrument \
                     list's, so the run is refused rather than reported with a tick it may not have had"
                )
            });
        };
        let window = window.get_or_init(|| {
            DatedTicksWindow::read(&*store, *venue, symbol, ts, end).unwrap_or_else(|e| {
                refuse(e);
                None
            })
        });
        if error.get().is_some() {
            return None;
        }
        if let Some(tick) = window.as_ref().and_then(|w| w.tick_at(ts)) {
            return tick;
        }
        match store.properties_as_of(*venue, symbol, ts) {
            Ok(record) => record.map(|p| p.tick_size),
            Err(vike_data::HistoryStoreError::Unsupported(_)) => None,
            Err(e) => {
                refuse(e);
                None
            }
        }
    }))
}

/// The run's slippage ([`vike_model::Costs::slippage`]) as the engine's terms, judged by the table's own
/// check (`vike_fills::market_impact::slippage_terms`).
fn slippage_terms(
    costs: &vike_model::Costs,
) -> Result<vike_fills::market_impact::ProfileEngineSlippageTerms, HarnessError> {
    vike_fills::market_impact::slippage_terms(costs.slippage.as_ref()).map_err(|refusal| {
        HarnessError::from(RefusalBacktestProfile::StrategySlippageRefused { refusal })
    })
}

/// The phrase of the report line a series with no stored funding history gets (`funding_for_series`:
/// `NoteBacktestData::NoFundingPerpetual` and `NoFundingAttached` spell it, held to it by
/// `crates/vike-backtest/src/run/data_notes_tests.rs`), which the realism stamp's funding term reads that line by
/// (`crates/vike-backtest/src/run/report.rs`'s `funding_words`).
pub(crate) const NO_FUNDING_HISTORY: &str = "the store holds no funding history";

/// What each option of a run charged at `PercentOfUnderlying` (a schedule its strategy states) pays its commission
/// on (`vike_simulator::StrategyEngineConfig::commission_underlyings`): the series of
/// its underlying the run loads (`vike_catalog::option_underlyings`), or a REFUSAL when it loads none,
/// because the commission would then be charged on the premium, under the venue's by the underlying-to-premium
/// ratio (a measured deribit fill: 0.2318 paid, 0.0057 on the premium).
fn commission_underlyings_for_run(
    schedule: Option<vike_model::CommissionSchedule>,
    series: &[crate::run::tick_replay::ProfileDataSeries],
) -> Result<Vec<(String, String)>, HarnessError> {
    let mut out = Vec::new();
    if !matches!(schedule, Some(vike_model::CommissionSchedule::PercentOfUnderlying { .. })) {
        return Ok(out);
    }
    for s in series {
        let Some(names) = vike_catalog::option_underlyings(&s.venue, &s.symbol) else { continue };
        let loaded =
            names.iter().find(|n| series.iter().any(|x| x.venue == s.venue && x.symbol == **n));
        let Some(underlying) = loaded else {
            // `Data`: what the profile means against its slice.
            return Err(HarnessError::Data(format!(
                "{} on {} is an option, and its commission is a share of its UNDERLYING (min(bps x underlying, \
                 cap x premium), the strategy's commission): this run loads no series of the underlying, so the commission would \
                 be charged on the premium instead, about the underlying-to-premium ratio too low. Add {} \
                 or {} on {} to the run's symbols",
                s.symbol, s.venue, names[0], names[1], s.venue
            )));
        };
        out.push((s.leg_name(), underlying.clone()));
    }
    Ok(out)
}

/// [`commission_underlyings_for_run`] for `[data.options]`' legs: a leg charged at `PercentOfUnderlying` pays it on the
/// table's settling series, the price the run holds of the leg's underlying (a coin leg's name names none that
/// `vike_catalog::option_underlyings` could find, and a USDC leg's is the series the profile chose to settle on).
fn option_commission_underlyings(
    options: &super::profile::ProfileDataOptions,
    schedule: Option<vike_model::CommissionSchedule>,
) -> Vec<(String, String)> {
    if !matches!(schedule, Some(vike_model::CommissionSchedule::PercentOfUnderlying { .. })) {
        return Vec::new();
    }
    options.legs.iter().map(|leg| (leg.clone(), options.underlying.clone())).collect()
}

/// **Refuse a run over a symbol that cannot be booked in the run's ledger currency** (decision 0183,
/// item 13).
///
/// Without a conversion pair the simulator books `price * quantity` in whatever unit the series is
/// quoted in, into ONE cash pool. That is exact when the pool's currency IS the series' quote currency
/// and wrong by the rate otherwise: USDJPY at 150 read as dollars books 150 times the real dollars of
/// PnL, commission and margin (100,000 units closed 0.10 higher is 10,000 JPY, which is 10,000 / 150.10 =
/// 66.62 USD, not 10,000 USD), EURGBP 1.35 times too few, and a percent-of-equity order is sized
/// against the wrong notional. A symbol whose quote has a pair (`account.conversion`, decision 0243) is
/// booked at its rate instead, so a profile run hands this guard only the symbols no pair books
/// (`crate::run::data_plan::quoted_in`).
///
/// `account_currency` is the run's `account.account_currency` (`None` = the dollar). A symbol passes when its
/// NAME states exactly that quote; on the dollar ledger a name that states no fiat quote (crypto, a
/// bare coin) passes too, which is what kept every run that worked running, and on any other ledger
/// it does not (`vike_catalog::off_ledger_list` carries the rule). A currency the build does not
/// know is a [`HarnessError::Validation`], as at profile load.
///
/// This is the door of every run that CAN state a ledger (a profile): its sentences name
/// `account.account_currency`. A door that cannot (the Studio's picker) calls
/// [`refuse_foreign_quoted_picks`] instead, which says the same thing in words that do not send a
/// user to a key they have no way to set. A profile run and the tick replay read each symbol's quote off its
/// KEPT row where they hold one (`refuse_off_ledger_series`, `refuse_off_ledger_kept`); this name-only form is
/// for a caller that holds neither the venue nor the rows.
pub fn refuse_foreign_quoted_symbols<'a>(
    symbols: impl IntoIterator<Item = &'a str>,
    account_ccy: Option<&str>,
) -> Result<(), HarnessError> {
    let quoted = symbols
        .into_iter()
        .map(|s| (s, vike_catalog::fiat_quote_of(s).map(vike_model::FiatQuote::Code)));
    refuse_off_ledger(quoted, account_ccy, RunLedgerDoor::Profile)
}

/// [`refuse_foreign_quoted_symbols`] over a PROFILE's `(venue, symbol)` series, each quote read off its KEPT
/// row where the run holds one (`ProfileBacktest::kept`, `KeptRows::fiat_quote`), else off its name: the guard
/// every profile run takes.
pub(crate) fn refuse_off_ledger_series<'a>(
    profile: &ProfileBacktest,
    series: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<(), HarnessError> {
    refuse_off_ledger_kept(&profile.kept, series, profile.account.account_currency.as_deref())
}

/// [`refuse_off_ledger_series`] for a door that holds the KEPT rows (`kept`) and the ledger (`account_ccy`) but no
/// profile: the tick replay, in the same words.
pub(crate) fn refuse_off_ledger_kept<'a>(
    kept: &super::KeptRows,
    series: impl IntoIterator<Item = (&'a str, &'a str)>,
    account_ccy: Option<&str>,
) -> Result<(), HarnessError> {
    let quoted = series.into_iter().map(|(venue, s)| (s, kept.fiat_quote(venue, s)));
    refuse_off_ledger(quoted, account_ccy, RunLedgerDoor::Profile)
}

/// [`refuse_foreign_quoted_symbols`] for a door with NO profile and so no way to state a ledger: it
/// books in the dollar, and a symbol `(venue, symbol)` quoted in another fiat currency (its `kept` row's
/// quote, else its name's) is refused in words that send the user to a profile run
/// (`account.account_currency`) rather than to a key they cannot set. Public for the Studio's loaders, which
/// call it.
pub fn refuse_foreign_quoted_picks<'a>(
    series: impl IntoIterator<Item = (&'a str, &'a str)>,
    kept: &super::KeptRows,
) -> Result<(), HarnessError> {
    let quoted = series.into_iter().map(|(venue, s)| (s, kept.fiat_quote(venue, s)));
    refuse_off_ledger(quoted, None, RunLedgerDoor::Picker)
}

/// Which kind of door is refusing, which decides only the WORDS of the way out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunLedgerDoor {
    /// A profile run: `account.account_currency` is the user's to set.
    Profile,
    /// A picker or a wire request: there is no ledger field, the run is on the dollar.
    Picker,
}

/// The body of both refusals. The way out it suggests is one that would NOT be refused itself: a
/// candidate ledger (each quote the names state, and the dollar) is offered only when
/// `vike_catalog::off_ledger_list` accepts EVERY symbol on it, so `[EURGBP, BTCUSDT]` is never told
/// to use `account.account_currency = "GBP"` only to be refused again for `BTCUSDT`.
fn refuse_off_ledger<'a>(
    quoted: impl IntoIterator<Item = (&'a str, Option<vike_model::FiatQuote>)>,
    account_ccy: Option<&str>,
    door: RunLedgerDoor,
) -> Result<(), HarnessError> {
    use vike_model::{DEFAULT_CURRENCY, FiatQuote};
    let ledger = super::profile::resolve_ledger_currency(account_ccy)?;
    let quoted: Vec<(&str, Option<FiatQuote>)> = quoted.into_iter().collect();
    let off_ledger =
        |ledger: &str| vike_catalog::off_ledger_list_of(quoted.iter().copied(), ledger);
    let Some(list) = off_ledger(ledger) else {
        return Ok(());
    };
    // The distinct quotes the symbols are in, first-seen (an unknown one is no currency to book or convert in).
    let mut quotes: Vec<&'static str> = Vec::new();
    for (_, quote) in &quoted {
        if let Some(FiatQuote::Code(quote)) = *quote
            && !quotes.contains(&quote)
        {
            quotes.push(quote);
        }
    }
    // The ledger that WOULD take every symbol, if any: each stated quote, then the dollar.
    let mut candidates = quotes.clone();
    if !candidates.contains(&DEFAULT_CURRENCY) {
        candidates.push(DEFAULT_CURRENCY);
    }
    let viable = candidates.into_iter().filter(|c| *c != ledger).find(|c| off_ledger(c).is_none());

    let rate = match (quotes.as_slice(), door) {
        ([only], RunLedgerDoor::Profile) if *only != ledger => format!(
            "Booking them in {ledger} needs a {only}/{ledger} conversion-rate series: name its pair as \
             account.conversion.{only} = \"<series>\" in a profile backtest, the door that reads one \
             (decision 0243). Without it: "
        ),
        ([only], RunLedgerDoor::Picker) if *only != ledger => format!(
            "Booking them in {ledger} would need a {only}/{ledger} conversion-rate series, which this \
             door does not carry. "
        ),
        _ => String::new(),
    };
    let unknown =
        quoted.iter().any(|(_, q)| matches!(q, Some(FiatQuote::Unknown | FiatQuote::Minor(_))));
    let way_out = match (viable, door) {
        // A broker's symbol of no known currency, or a row quoted in a minor unit (`KeptRows::fiat_quote`): no ledger
        // and no pair books it.
        _ if unknown => "A symbol of an unknown quote currency fits no ledger: its venue's KEPT instrument row \
             (the datahub's <project>/instruments/<venue>.json) must state the currency, and its name names \
             none. Refresh that venue's instrument list, or backtest a symbol whose currency is known"
            .to_string(),
        (Some(q), RunLedgerDoor::Profile) if q == DEFAULT_CURRENCY => format!(
            "Run them on the dollar ledger (leave account.account_currency out, or set it to \"{q}\"), \
             or backtest only symbols quoted in {ledger}"
        ),
        (Some(q), RunLedgerDoor::Profile) => format!(
            "Either state the ledger in their own currency (account.account_currency = \"{q}\", with \
             account.initial_capital and every other money value of the profile written in {q}, and read the \
             result in {q}), or backtest a {ledger}-quoted symbol"
        ),
        (Some(q), RunLedgerDoor::Picker) => format!(
            "This door has no ledger field, so it cannot book them: run them from a profile that \
             states account.account_currency = \"{q}\" (`vike-trader backtest run --profile …`, or `--set \
             account.account_currency={q}`) with account.initial_capital written in {q}, or pick a {ledger}-quoted \
             symbol"
        ),
        (None, door) => {
            let split = if quotes.len() >= 2 {
                "One run books ONE currency, so symbols quoted in different currencies share it \
                 only through a conversion-rate series per currency"
            } else {
                "No single ledger currency books all of them: a fiat-quoted symbol fits only its \
                 own currency's ledger, and a name that states no fiat quote (a crypto or stock \
                 name) fits only the dollar ledger"
            };
            match door {
                RunLedgerDoor::Profile => format!(
                    "{split}. Name a conversion pair for each quote currency that is not {ledger} \
                     (account.conversion.<QUOTE> = \"<series>\", decision 0243) and one profile \
                     backtest books them all in {ledger}, or split them into separate runs, each with \
                     account.account_currency set to the currency its symbols are quoted in"
                ),
                RunLedgerDoor::Picker => format!(
                    "{split}. This door has no ledger field: run each group from its own profile, \
                     with account.account_currency set to the currency its symbols are quoted in"
                ),
            }
        }
    };
    let stated = match (door, account_ccy) {
        (RunLedgerDoor::Picker, _) => {
            "this door has no ledger field, so the run books in USD".into()
        }
        (RunLedgerDoor::Profile, None) => {
            "account.account_currency is absent, which means USD".to_string()
        }
        (RunLedgerDoor::Profile, Some(currency)) => {
            format!("account.account_currency is {:?}", currency.trim())
        }
    };
    // The measured size of the error, said once and only where "dollars" is the unit being misread.
    let size_of_it = if ledger == DEFAULT_CURRENCY {
        " (USDJPY at 150 books 150 times the real dollars, EURGBP 1.35 times too few)"
    } else {
        ""
    };
    Err(HarnessError::Data(format!(
        "the run is refused: {list} cannot be booked in the {ledger} ledger of this run \
         ({stated}). The simulator keeps ONE cash pool in ONE currency and converts a quote \
         currency only through a conversion pair (the one a profile names, else one its symbol's \
         venue holds), so it would book that currency's \
         PnL, commissions and margin as \
         {ledger}{size_of_it} and size percent-of-equity orders against the wrong notional. \
         {rate}{way_out}"
    )))
}

/// **Refuse a coin-margined (inverse) contract at a door that books every symbol in dollars**: the
/// Studio's picks, which hand the engine no contract value, and a tick replay whose
/// params carry none for it. The kind comes from the name (`vike_catalog::is_inverse_contract`): a run
/// holds no row of the contract.
///
/// Booked at the simulator's default linear value, `BTC-PERPETUAL`'s order of 10 (10 dollars) reads
/// 657,000 at 65,700, and its cash, commissions and margin with it. A PROFILE run books a deribit or bybit inverse
/// contract in its settle coin instead ([`run_ledger_coin`], decisions 0170's amendments and 0258).
pub fn refuse_inverse_contracts<'a>(
    series: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<(), HarnessError> {
    let named = inverse_rows(series, |_| true);
    if named.is_empty() {
        return Ok(());
    }
    Err(HarnessError::Data(format!(
        "the run is refused: {} is a coin-margined (inverse) contract. Its quantity is a quote-currency \
         amount, so the price does not enter its value, and its PnL is not price difference times size. \
         This door books every symbol in dollars as size x price x multiplier, so it would value an order \
         of 10 on BTC-PERPETUAL at 65,700 at 657,000 instead of 10, and its cash, commissions and margin with it. \
         Run it from a profile, which books a deribit or bybit inverse contract in its settle coin, or \
         backtest the linear contract of the same coin (a USDT or USDC book)",
        named.join(", ")
    )))
}

/// The `"SYMBOL on VENUE"` rows of the inverse contracts of `series` that `keep` keeps, each once, in
/// first-seen order: the phrase every inverse refusal names its offenders with.
fn inverse_rows<'a>(
    series: impl IntoIterator<Item = (&'a str, &'a str)>,
    keep: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut named: Vec<String> = Vec::new();
    for (venue, symbol) in series {
        let row = format!("{symbol} on {venue}");
        if vike_catalog::is_inverse_contract(venue, symbol) && keep(venue) && !named.contains(&row)
        {
            named.push(row);
        }
    }
    named
}

/// **A run over coin-margined (inverse) contracts is a COIN LEDGER** (decision 0258, which live and
/// paper book by): its cash, balance, trades' PnL, commissions and funding are amounts of the contracts' settle
/// coin, and `account.initial_capital` is read in that coin. The settle coin and each symbol's
/// `vike_model::ContractValue` are the catalog's answers (`vike_catalog::inverse_settle_coin`,
/// `vike_catalog::kept_contract_value`): deribit's and bybit's dollar off the NAME, a binance COIN-M or okx face off
/// the contract's KEPT row alone.
#[derive(Debug, Clone, PartialEq)]
pub struct RunLedgerCoin {
    /// The settle coin (`BTC`): the run's ledger currency.
    pub coin: String,
    /// Each inverse symbol's value, the run's `StrategyEngineConfig::contract_values`.
    pub values: Vec<(String, vike_model::ContractValue)>,
}

/// The coin ledger of `series` (`(venue, symbol)` rows; `kept`, the run's kept instrument rows), `None` when no
/// symbol is inverse (its KEPT row's margining where the run holds one, `vike_catalog::kept_is_inverse_contract`:
/// bybit's spot `USDTUSD` is not a one-dollar inverse contract; else its name's), or a refusal:
///
/// - an inverse contract whose face value only its row states (binance COIN-M's `contractSize`, okx's
///   `ctVal`) and the run holds no kept row of it (`vike_catalog::kept_contract_value`): a guessed 100 would book
///   every number wrong by that factor;
/// - an inverse contract beside a linear symbol, or two settle coins: the simulator keeps ONE cash pool
///   in ONE currency and holds no rate series.
pub fn run_ledger_coin<'a>(
    series: impl IntoIterator<Item = (&'a str, &'a str)>,
    kept: &super::KeptRows,
) -> Result<Option<RunLedgerCoin>, HarnessError> {
    let series: Vec<(&str, &str)> = series.into_iter().collect();
    let inverse: Vec<(&str, &str)> = series
        .iter()
        .copied()
        .filter(|(venue, symbol)| {
            vike_catalog::kept_is_inverse_contract(venue, symbol, kept.row(venue, symbol))
        })
        .collect();
    if inverse.is_empty() {
        return Ok(None);
    }
    // Each inverse symbol's value is the catalog's (`vike_catalog::kept_contract_value`, the value a paper book
    // books), its face its KEPT row's where only that row states it, `None` where no row the run holds states it.
    let mut values: Vec<(String, vike_model::ContractValue)> = Vec::new();
    let mut rowless: Vec<String> = Vec::new();
    for &(venue, symbol) in &inverse {
        match vike_catalog::kept_contract_value(venue, symbol, kept.row(venue, symbol)) {
            Some(value) if values.iter().all(|(s, _)| s != symbol) => {
                values.push((symbol.to_string(), value));
            }
            Some(_) => {}
            None => {
                let row = format!("{symbol} on {venue}");
                if !rowless.contains(&row) {
                    rowless.push(row);
                }
            }
        }
    }
    if !rowless.is_empty() {
        return Err(HarnessError::Data(format!(
            "the run is refused: {} is a coin-margined (inverse) contract whose face value (the dollars \
             one contract is worth: binance COIN-M's contractSize, okx's ctVal) only the contract's own \
             row states, and this run holds no kept row of it (the datahub's \
             <project>/instruments/<venue>.json lists none, or this run's store serves no list); a guessed \
             100 would book every number wrong by that factor. Refresh that venue's instrument list, or \
             backtest the same coin's inverse contract on deribit or bybit, or its linear contract (a USDT \
             or USDC book)",
            rowless.join(", ")
        )));
    }
    let mut linear: Vec<String> = Vec::new();
    for (venue, symbol) in &series {
        let row = format!("{symbol} on {venue}");
        if !vike_catalog::kept_is_inverse_contract(venue, symbol, kept.row(venue, symbol))
            && !linear.contains(&row)
        {
            linear.push(row);
        }
    }
    let mut coins: Vec<String> = Vec::new();
    for coin in inverse.iter().filter_map(|(v, s)| vike_catalog::inverse_settle_coin(v, s)) {
        if !coins.contains(&coin) {
            coins.push(coin);
        }
    }
    if !linear.is_empty() || coins.len() != 1 {
        let inverse = inverse_rows(inverse.iter().copied(), |_| true).join(", ");
        let mix = if linear.is_empty() {
            format!("{inverse} settle in {}", coins.join(" and "))
        } else {
            format!("{inverse} books in its settle coin and {} in dollars", linear.join(", "))
        };
        return Err(HarnessError::Data(format!(
            "the run is refused: {mix}, and the simulator keeps ONE cash pool in ONE currency with no \
             conversion-rate series. Split them into separate runs, one settle coin each"
        )));
    }
    Ok(Some(RunLedgerCoin { coin: coins.remove(0), values }))
}

/// The ledger currency a report of `profile` must NAME: a coin ledger's settle coin, else
/// `ProfileAccount::off_dollar_ledger` (a fiat ledger off the dollar), else `None` (the dollar, unlabelled).
pub(crate) fn ledger_label(profile: &ProfileBacktest) -> Option<String> {
    let series = profile.data.resolved_series();
    match run_ledger_coin(
        series.iter().map(|s| (s.venue.as_str(), s.symbol.as_str())),
        &profile.kept,
    ) {
        Ok(Some(ledger)) => Some(ledger.coin),
        _ => profile.account.off_dollar_ledger().map(str::to_string),
    }
}

/// [`run_ledger_coin`] of a PROFILE, refusing the knobs a coin ledger does not book yet: every one is linear
/// at its site, so it would size or price the coin as dollars.
///
/// - `account.account_currency`: a fiat ledger's label, where the run's money is the settle coin;
/// - `account.multiplier` / `multipliers`: the face value is the venue's, read off the name.
///
/// The `market_impact` slippage and `exchange.volume_limit` run: the series' volume unit is [`volume_unit`]'s rule.
pub(crate) fn profile_run_ledger_coin(
    profile: &ProfileBacktest,
) -> Result<Option<RunLedgerCoin>, HarnessError> {
    let series = profile.data.resolved_series();
    let Some(ledger) = run_ledger_coin(
        series.iter().map(|s| (s.venue.as_str(), s.symbol.as_str())),
        &profile.kept,
    )?
    else {
        return Ok(None);
    };
    let e = &profile.account;
    let knob = [
        (e.account_currency.is_some(), "account.account_currency (its money is the settle coin)"),
        (e.multiplier != 1.0 || !e.multipliers.is_empty(), "account.multiplier(s)"),
    ]
    .into_iter()
    .filter_map(|(set, name)| set.then_some(name))
    .collect::<Vec<_>>();
    if knob.is_empty() {
        return Ok(Some(ledger));
    }
    Err(HarnessError::Data(format!(
        "a coin-margined run books in its settle coin {} (account.initial_capital is {} too), and these keys are not \
         booked in it yet: {}. Drop them from this profile",
        ledger.coin,
        ledger.coin,
        knob.join(", ")
    )))
}

/// What a series' VOLUME counts against its orders' quantity ([`volume_unit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VolumeUnit {
    /// The order's own unit (a linear base, an inverse venue's contracts): compared with the size.
    Order,
    /// The settle coin of an inverse contract whose orders count contracts.
    Coin,
    /// Contracts of a per-instrument size only the instrument's row states, which a run does not hold.
    Unstated,
}

/// **What a stored series' VOLUME counts**, the one rule the volume cap and the impact model read, by
/// venue, lane and contract kind. The venue's facts are its row (`vike_venues::venue_history_facts::stored_volume_for`):
/// each venue's own field, which its bridge stores verbatim except okx's candles, whose bridge stores the base
/// column (`crates/bridges/okx/src/history.rs`'s `volume_column`):
///
/// | series | candles (the bar lane: the plain series) | trade prints (the tick lane) |
/// |---|---|---|
/// | deribit inverse | the COIN: `volume`, `cost` being the dollars (`crates/bridges/deribit/src/history.rs`) | dollars, the order's unit: `amount` (`crates/bridges/deribit/src/feed/decode.rs`) |
/// | bybit inverse | contracts of one dollar, the order's unit: `volume`, `turnover` being the coin (`crates/bridges/bybit/src/history.rs`) | contracts: `v` (`crates/bridges/bybit/src/feed/tick/mod.rs`) |
/// | okx inverse | the COIN: `volCcy` | contracts, the order's unit: `sz` |
/// | binance COIN-M | the COIN: the kline's base-asset column (`crates/bridges/binance/src/history.rs`'s `BINANCE_KLINE_COIN_M`) | contracts, the order's unit |
/// | okx linear swap, future or option | the base: `volCcy`, `vol` being contracts of `ctVal` | contracts of `ctVal`: `sz`, UNSTATED |
/// | every other linear series | the base, the order's unit | the base |
///
/// Bars built from trades (a tardis backfill's, binance's aggregated trades) are a `source=` lane of their
/// own, which no backtest reads.
pub(crate) fn volume_unit(venue: &str, symbol: &str, lane: ReplayKind) -> VolumeUnit {
    // shortcut: a provider's market run (`data.market`) reads its venue's CANDLE unit, and tardis' bars built from an
    // inverse contract's prints count dollars; pass the bars' lane here when such a run sets `exchange.volume_limit`.
    let inverse = vike_catalog::is_inverse_contract(venue, symbol);
    // A word that names no venue reads the fallback row (`user`'s: a book with no venue behind it).
    let row = vike_venues::venue_history_facts::stored_volume_for(
        vike_model::Venue::from_word(venue).unwrap_or(vike_model::Venue::User),
    );
    match lane {
        ReplayKind::Bar if row.bars_count_the_coin(inverse) => VolumeUnit::Coin,
        ReplayKind::Tick
            if row.linear_prints_count_an_instrument_size
                && !inverse
                && !vike_catalog::names_spot_pair(venue, symbol) =>
        {
            VolumeUnit::Unstated
        }
        _ => VolumeUnit::Order,
    }
}

/// The run's `StrategyEngineConfig::coin_volume` on `lane` (the inverse symbols whose volume counts the coin,
/// [`volume_unit`]), refusing `exchange.volume_limit` and the `market_impact` slippage over a series whose volume is
/// [`VolumeUnit::Unstated`]: a cap or a charge in the wrong unit is wrong by the contract size. `impact`: the run's
/// slippage is that model (a strategy's stated slippage, `super::costs`).
pub(crate) fn coin_volume(
    profile: &ProfileBacktest,
    lane: ReplayKind,
    impact: bool,
) -> Result<Vec<String>, HarnessError> {
    let series = profile.data.resolved_series();
    let unit =
        |s: &crate::run::tick_replay::ProfileDataSeries| volume_unit(&s.venue, &s.symbol, lane);
    let e = &profile.exchange;
    if e.volume_limit.is_some_and(|v| v != 0.0) || impact {
        let unstated = series.iter().filter(|s| unit(s) == VolumeUnit::Unstated);
        let rows: Vec<String> = unstated.map(|s| format!("{} on {}", s.symbol, s.venue)).collect();
        if !rows.is_empty() {
            return Err(HarnessError::Data(format!(
                "exchange.volume_limit and the market_impact slippage model compare an order with \
                 the series' volume, and \
                 the trade prints of {} count it in contracts of the instrument's ctVal, which only its \
                 row states and a backtest does not hold, where an order counts the base. Run it on the \
                 bar lane, whose candles state the base, or drop those keys",
                rows.join(", ")
            )));
        }
    }
    Ok(series.iter().filter(|s| unit(s) == VolumeUnit::Coin).map(|s| s.leg_name()).collect())
}

/// `[run.sizer]` sizes no order a strategy file places (a file places its own quantities through the order seam),
/// so a run that states one is REFUSED as it starts, naming where the size is now: the strategy's
/// `[strategy.params] size` (the trade-size spec of 2026-12-17). Only a run's START: a saved run's profile that
/// carries `run.sizer.*` still reads.
fn refuse_run_sizer(profile: &ProfileBacktest) -> Result<(), HarnessError> {
    match profile.run.sizer {
        Some(_) => Err(HarnessError::from(RefusalBacktestProfile::RunSizerMoved)),
        None => Ok(()),
    }
}

/// Refuse a multi-symbol universe whose series are not the same length, or whose bar `i` opens at two
/// instants in two series ([`RefusalBacktestProfile::DataSeriesMisaligned`], the first such index).
///
/// `StrategyEngine::new` carries `assert!(lengths.len() <= 1, ...)` — a plain `assert!`, so it
/// fires in release — and nothing between the store and it aligns anything. Left alone, a universe
/// whose members have different listing dates aborts the process AFTER the whole store scan is
/// paid for, with a message naming neither symbol.
///
/// One length is not one clock: two members with holes at different hours hold as many bars each, and
/// the engine, which steps by index, would fold one member's 10:00 bar with the other's 11:00 one. The
/// timestamps are compared per index as `vike_analytics`'s `permute_bars` already does.
///
/// This is the pre-flight the tick lane already performs: `tick_replay`'s `tape_of`
/// returns `TickReplayError::MisalignedSeededBars`. ⚠ It refuses rather than repairing: forward-fill and
/// intersection are a profile key in a later plan, and picking one here would silently change what
/// a run means.
fn refuse_ragged_series(loaded: &[(String, Vec<Bar>)]) -> Result<(), HarnessError> {
    if loaded.len() < 2 {
        return Ok(());
    }
    let first_len = loaded[0].1.len();
    if loaded.iter().all(|(_, s)| s.len() == first_len) {
        let (first, head) = &loaded[0];
        for (other, bars) in &loaded[1..] {
            if let Some(index) = head.iter().zip(bars).position(|(a, b)| a.timestamp != b.timestamp)
            {
                return Err(HarnessError::from(RefusalBacktestProfile::DataSeriesMisaligned {
                    index,
                    first: first.clone(),
                    first_ts: head[index].timestamp,
                    other: other.clone(),
                    other_ts: bars[index].timestamp,
                }));
            }
        }
        return Ok(());
    }
    let mut rows: Vec<String> =
        loaded.iter().map(|(symbol, s)| format!("{symbol}={}", s.len())).collect();
    rows.sort();
    Err(HarnessError::Data(format!(
        "the requested symbols returned series of different lengths ({}) — the bar engine requires \
         one row per symbol per step and refuses rather than guessing which rows to invent. A \
         member listed later than the window start, or a gap the store never filled, is the usual \
         cause; narrow the window to the range every symbol covers, or run them separately",
        rows.join(", ")
    )))
}

/// **A tick run over a series with a split later than its window's start is refused** (decision 0289): the tick lane
/// adjusts no price, so some of the window's ticks would be at the price before the split. A split at or before the
/// start leaves every tick of the window at the new price, and the run goes ahead unchanged.
fn refuse_split_ticks<'a>(
    profile: &ProfileBacktest,
    series: impl IntoIterator<Item = (&'a str, &'a str)>,
    range: vike_data::TimestampRange,
) -> Result<(), HarnessError> {
    for (venue, symbol) in series {
        if let Some((_, split)) = profile
            .kept
            .splits_of(venue, symbol)?
            .into_iter()
            .find(|(at, _)| range.start.is_none_or(|start| start < *at))
        {
            return Err(HarnessError::Data(format!(
                "{symbol} on {venue} has a split dated {} (×{}) after this run's start, and the tick lane \
                 adjusts no price: run it on bars, which are split-adjusted, or start the window on {} or later",
                split.date, split.ratio, split.date
            )));
        }
    }
    Ok(())
}

/// Load this profile's BAR series from `store`, one `load_bars` per RESOLVED series (a cross-venue
/// `[[data.series]]` slice reads each series from its own venue; the single-venue form expands to
/// the same thing), window-joining the stored market `funding` series when `attach_funding` is on.
///
/// Extracted from [`run_backtest`]'s bar arm (a pure code move) so the walk-forward runner loads
/// the SAME bars — funding join included — as a plain run of the same profile.
///
/// `cancel` is read before EACH series load ([`stop_if_cancelled`]): a wide universe is one store
/// scan per symbol, and a caller whose client has gone stops paying for the scans it has not
/// started. `None` reads nothing.
///
/// `data_warnings` collects what the load found and ran anyway, for the caller's report.
///
/// The second half of the answer is the engine's FUNDING SCHEDULE (`attach_funding_series`), which the
/// caller hands to every engine it builds over these bars (`StrategyEngineConfig::funding_schedule`), a
/// walk-forward window's included: the schedule spans the whole range, and a window charges only the
/// instants inside it.
pub(crate) fn load_profile_bars(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    cancel: Option<&AtomicBool>,
    data_warnings: &mut Vec<vike_analytics::record::DataWarning>,
) -> Result<RunBars, HarnessError> {
    let range = profile.range()?;
    let mut schedule = FundingSchedule::new();
    let mut closes: BarCloses = None;
    // A lane's or a file's bars are not the venue's candles, and the report says so (decision 0268).
    data_warnings.extend(bar_source::source_line(profile));
    let loaded: Vec<(String, Vec<Bar>)> = profile
        .data
        .resolved_series()
        .iter()
        .map(|s| {
            stop_if_cancelled(cancel)?;
            let interval = &profile.data.interval;
            // A trade-count word folds the venue's stored trades (decision 0315; one series, refused otherwise at
            // load); any other is split-adjusted where the operator entered a split of the series, the report saying
            // so.
            let price = match vike_marketdata::interval::count_of(interval) {
                Some(n) => {
                    let (bars, counted) = bar_source::load_count_bars(
                        store.as_ref(),
                        &s.venue,
                        &s.symbol,
                        interval,
                        n,
                        range,
                    )?;
                    closes = Some(counted);
                    bars
                }
                None => bar_source::load_series_bars(
                    profile,
                    store,
                    &s.venue,
                    &s.symbol,
                    interval,
                    range,
                    data_warnings,
                )?,
            };
            // The stored market `funding` series for that same `(venue, symbol)`, when the run
            // attaches it, becomes the engine's schedule.
            let (venue, symbol) = (s.venue.as_str(), s.symbol.as_str());
            if let Some(charges) = funding_for_series(
                profile.run.attach_funding,
                store.as_ref(),
                venue,
                symbol,
                range,
                &price,
                data_warnings,
            )? {
                schedule.push((s.leg_name(), Arc::new(charges)));
            }
            Ok((s.leg_name(), price))
        })
        .collect::<Result<Vec<_>, HarnessError>>()?;
    refuse_ragged_series(&loaded)?;
    Ok((loaded, schedule, closes))
}

/// Load the opt-in INTRABAR DETAIL TAPE (`data.detail_interval`) — one finer series per resolved
/// symbol, over the SAME range as the coarse bars — in the shape
/// [`vike_simulator::StrategyEngineConfig::granular_by_symbol`] takes. EMPTY when the key is absent, which is the
/// byte-identical no-op: `StrategyEngine::new` buckets nothing and every symbol fills on the
/// coarse lane.
///
/// # What this door unlocks, and why the engine half already existed
///
/// The granular sub-bar lane (`StrategyEngine::fill_pending_granular`, and the per-coarse-step
/// bucketing in `StrategyEngine::new`) has been in the engine since the port and could be reached
/// by NO profile: nothing in `super::profile` assigned `granular_by_symbol`, so the finest fill
/// tier this engine has was live code with no door. That is why this is a loader rather than a
/// second replay engine — the ambiguity resolution item 2 asks for is what
/// `fill_pending_granular` already does by walking sub-bars in time order instead of handing the
/// triggered pair to `vike_fills::resolve_intrabar_fills` to order adverse-first.
///
/// # Three properties that are load-bearing rather than incidental
///
/// 1. **The symbol list is `ProfileData::resolved_series`, the same list the coarse load walks.**
///    `StrategyEngine::new` `expect`s that every `granular_by_symbol` key is a symbol of the run
///    (the third undocumented-abort panic recorded on that function), and building the two lists
///    from one source makes that panic unreachable from this door BY CONSTRUCTION rather than by
///    a check that could rot.
/// 2. **[`refuse_ragged_series`] is deliberately NOT applied.** The coarse series must be
///    length-aligned because the bar engine takes one row per symbol per step; the detail series
///    are bucketed per symbol INDEPENDENTLY and never indexed in lockstep, so two symbols whose
///    finer tapes have different lengths are correct rather than ragged.
/// 3. **An EMPTY detail series is refused, not skipped.** `StrategyEngine::new` has
///    `if subs.is_empty() { continue; }`, so a symbol the store holds no finer series for would
///    silently fall back to the coarse guessing lane while the operator believed the realism knob
///    was on — the same silence the lane-asymmetric section refusals exist to stop, landing on
///    a per-symbol basis where it is harder to notice. It is an I/O-time refusal because nothing
///    load-time can know what the store holds (the shape `resolution_build`'s winners-coverage
///    check already uses), and the read's own: `bar_source::load_series_bars` refuses an empty
///    read.
pub(super) fn load_profile_detail_bars(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Result<Vec<(String, Vec<Bar>)>, HarnessError> {
    let Some(interval) = profile.data.detail_interval.as_deref() else {
        return Ok(Vec::new());
    };
    // The raw string is what the store is asked for, but the value is only legitimate if it
    // RESOLVES: the parse, the bar-mode-only rule and the strictly-finer-than-base comparison all
    // live on `ProfileData::detail_interval_ms`, and this call is where they are raised on the run
    // path. Discarding the millisecond answer is deliberate — the engine buckets by timestamp
    // against the coarse bars' own edges and needs no step size of its own.
    profile.data.detail_interval_ms()?;
    let range = profile.range()?;
    profile
        .data
        .resolved_series()
        .iter()
        .map(|s| {
            // From the same lane as the coarse bars when the profile names one (`data.source`), adjusted by the
            // same splits; the coarse load already put their report lines in the run's data warnings.
            // An empty read is refused by the read itself.
            let subs = bar_source::load_series_bars(
                profile,
                store,
                &s.venue,
                &s.symbol,
                interval,
                range,
                &mut Vec::new(),
            )?;
            Ok((s.leg_name(), subs))
        })
        .collect()
}

/// Run one backtest profile end-to-end: resolve the strategy, load the configured data slice
/// from `store`, and run it (bar-mode `StrategyEngine` or tick-mode `replay_ticks`).
pub fn run_backtest(
    profile: &ProfileBacktest,
    // `Arc<dyn HistoryStore>`, not the concrete `HistoryStoreDataFusion`, so any store implementing the trait
    // can drive a single run — the `backtesthub` bin hands it the routed datahub client.
    // (It was written for vike-backfill's `poly_ch_backtest` bin and that bin's
    // `ClickHousePolyHistStore`, the #691 ClickHouse-reading backtest bridge — both deleted, the bin
    // by #2030 on 2026-09-20; the seam is what outlived them, and an archive-Parquet store dropped
    // into it unchanged.) The sweep entrypoints
    // (`sweep`/`euler`) take the SAME `Arc<dyn HistoryStore + Send + Sync>` — their rayon fan-out only
    // clones the `Arc` and calls this dispatcher, needing nothing beyond `Send + Sync`, which the
    // trait object provides — so the whole harness compiles against the trait with no DataFusion
    // (the harness never names the store engine; `vike-store` is a DEV dependency here).
    store: Arc<dyn HistoryStore + Send + Sync>,
) -> Result<TradingRecord, HarnessError> {
    run_backtest_cancellable(profile, store, None)
}

/// [`run_backtest`] with a STOP FLAG — what the backtesthub's `RunBacktest` arm calls with the
/// connection's peer-gone flag (`vike_backtesthub::backtesthub_server`'s `PeerWatch`). `None` is [`run_backtest`]
/// exactly: every check below is [`stop_if_cancelled`], which reads nothing when no flag is armed.
///
/// One run is ONE point, so the flag is read at its stage boundaries, not inside the engine: before
/// each series load (`load_profile_bars`), before the intrabar detail load, and once more before
/// the engine or the tick replay starts. ⚠ **A run already inside `StrategyEngine::run` or
/// `replay_ticks` finishes** — interrupting the fold would put a check on the engine's per-bar hot
/// path in `vike-simulator` for every run in the workspace — and its result is the caller's to discard.
pub fn run_backtest_cancellable(
    profile: &ProfileBacktest,
    store: Arc<dyn HistoryStore + Send + Sync>,
    cancel: Option<&AtomicBool>,
) -> Result<TradingRecord, HarnessError> {
    run_backtest_answering(profile, store, cancel, false, None, None, &|| 0_i64)
        .map(|(result, ..)| result)
}

/// A tick walk-forward's ONE tape: `profile`'s series over its whole range, read and prepared once
/// (`crate::run::tick_replay::prepare_walk`), every window's run a cut of it ([`run_backtest_over_tapes`] of the
/// window's profile).
///
/// ⚠ Its config is the DATA half of the tick arm's own (`run_backtest_answering`'s `TickReplayConfig` literal),
/// field for field, the engine params left at their defaults (the data half reads none of them). A field that arm
/// sets and this one does not makes every window's key differ from the walk's: each window then prepares its own
/// tape, a slower walk and never a wrong one (`crate::run::tick_replay::tapes`' key compares them).
pub(crate) fn tick_walk_tapes(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Result<TickTapes, HarnessError> {
    let config = TickReplayConfig {
        venue: profile.data.default_venue(),
        symbols: profile.data.symbols.clone(),
        series: (!profile.data.series.is_empty()).then(|| profile.data.series.clone()),
        range: profile.range()?,
        seed_bar_interval_ms: profile.run.seed_bar_interval_ms,
        seed_bar_count: vike_marketdata::interval::count_of(&profile.data.interval),
        params: StrategyEngineConfig::default(),
        snap_to_properties: profile.exchange.snap_to_properties,
        feed_latency: profile.run.feed_latency,
        reference: profile.data.reference.clone(),
        mark: profile.data.mark.clone(),
        feed_status: profile.data.feed_status,
    };
    prepare_walk(store, &config).map_err(HarnessError::from)
}

/// [`run_backtest`] for one point of a parameter search: a TICK run borrows its prepared tape from the search's
/// `tapes` (`crate::run::tick_replay::tapes`), preparing it there when it is the first point to need it, or a
/// tick walk-forward window's cut of the walk's one tape; a BAR run shares the bars the search loaded once (`bars`,
/// `BarTapes`), loading them there when it is the first point to need them (`None`: it loads its own). The same
/// run, bit for bit.
pub(crate) fn run_backtest_over_tapes(
    profile: &ProfileBacktest,
    store: Arc<dyn HistoryStore + Send + Sync>,
    tapes: &TickTapes,
    bars: Option<&BarTapes>,
) -> Result<TradingRecord, HarnessError> {
    run_backtest_answering(profile, store, None, false, Some(tapes), bars, &|| 0_i64)
        .map(|(result, ..)| result)
}

/// [`run_backtest_cancellable`]'s run, and a BAR run's event log (decision 0078's amendment of 2026-11-19): what a
/// single run the backtesthub saves keeps in place of its whole curve (`super::equity_log`'s module doc says which
/// runs answer none). The run itself is the same run, bit for bit: the log only records.
///
/// Beside them, how long its load and its engine took by `clock` (its caller's: this crate reads no ambient time),
/// read at the stages' boundaries alone, never per bar: from the first store read to the engine's start, and on to its
/// end. The report is its caller's to build and to time (`RunPhasesWire::report_ms` left 0).
pub fn run_backtest_logged(
    profile: &ProfileBacktest,
    store: Arc<dyn HistoryStore + Send + Sync>,
    cancel: Option<&AtomicBool>,
    clock: &dyn Clock,
) -> Result<(TradingRecord, Option<super::equity_log::EquityLog>, RunPhasesWire), HarnessError> {
    run_backtest_answering(profile, store, cancel, true, None, None, clock)
}

/// The one body of [`run_backtest_cancellable`], [`run_backtest_logged`] and [`run_backtest_over_tapes`]: `logged`
/// turns a bar run's log on, `tapes` is a search's prepared tick tapes, `bar_tapes` its loaded bars and `clock` what
/// [`run_backtest_logged`]'s phases are read by (the other two ask none).
fn run_backtest_answering(
    profile: &ProfileBacktest,
    store: Arc<dyn HistoryStore + Send + Sync>,
    cancel: Option<&AtomicBool>,
    logged: bool,
    tapes: Option<&TickTapes>,
    bar_tapes: Option<&BarTapes>,
    clock: &dyn Clock,
) -> Result<(TradingRecord, Option<super::equity_log::EquityLog>, RunPhasesWire), HarnessError> {
    // `run.events` picks the engine, before anything is built or read: `core` and `both` run at the bar door, `core`
    // at the sweep door too, and every other door refuses them by the door they came in at until its driver is built
    // (`crate::run::profile::EventsDoor`). A search's point (its tapes) came in at the sweep door.
    let door = match (profile.data.kind, tapes.is_some() || bar_tapes.is_some()) {
        (ReplayKind::Tick, _) => EventsDoor::Ticks,
        (_, true) => EventsDoor::Sweep,
        (_, false) => EventsDoor::Bars,
    };
    // `run.engine` picks the KIND of run before that: a vector run (`super::vector_route`) is refused here, before
    // anything is built or read, by the first thing it does not carry at this door, and by name when its file has no
    // vector export. It states no `run.events`, so the lines below build it and load for it as the simulator's run,
    // whose refusals and warnings it shares up to the bar arm's fork.
    let run_kind = super::vector_route::engine_at(profile.run.engine.as_deref(), profile, door)?;
    if run_kind == RunEngine::Vector {
        profile.one_strategy()?.build_vector()?;
    }
    let engine = refuse_unbuilt_events(profile.run.events.as_deref(), door)?;
    // What the run trades, built before anything is read: the one `[strategy]`, or a portfolio's mounts in mount
    // order (`mounts`' module doc), whose header laws and inputs are judged first (`ProfileBacktest::mount_laws`,
    // `mount_inputs`). Each engine the run steps builds its own: `simulator` the simulator's strategies, `core` the
    // core's alone (`super::core_route::mounts::strategies_of`: a run on the core never builds the simulator's strategy,
    // a `.rs` file's or a `.rhai` one's), `both` each. The series they read by name beside their own bars (decision
    // 0271), and whether those are read whole (a backtest-only file's, decision 0271's amendment of 2026-11-14), are
    // read off the build the run makes, the simulator's where it makes one. The refusal order follows: a file with no
    // core build (`RefusalBacktestProfile::RunEventsStrategyNoCore`) is refused by the core's build below, under `core`
    // and `both` alike, before `mount_laws`, the ledger refusals, the data pre-flight and the knobs
    // (`super::core_route::prepare`).
    if profile.is_portfolio() {
        // A profile built by hand meets the load-time rules here, in words, before the simulator's asserts.
        profile.validate()?;
    }
    let mut built: Vec<Box<dyn Strategy<vike_simulator::OrderBrokerSimulator>>> = match engine {
        // Empty, and its `built[0]` / `built.remove(0)` below unreachable: `refuse_unbuilt_events` answers `Core` only
        // at `EventsDoor::Bars` and `EventsDoor::Sweep` (no tick lane), whose bar arm steps the core's build instead.
        EventsEngine::Core => Vec::new(),
        EventsEngine::Simulator | EventsEngine::Both if profile.is_portfolio() => {
            profile.mounts.iter().map(|m| m.strategy.build()).collect::<Result<_, _>>()?
        }
        // On the tick lane a script whose orders start at a bar is refused here, before anything is read, and a
        // built strategy file that hears no tick is refused here after the build.
        EventsEngine::Simulator | EventsEngine::Both => {
            vec![profile.one_strategy()?.build_on(profile.data.kind)?]
        }
    };
    let core_built = match engine {
        EventsEngine::Simulator => None,
        EventsEngine::Core | EventsEngine::Both => {
            Some(super::core_route::mounts::strategies_of(profile, engine)?)
        }
    };
    profile.mount_laws()?;
    let (declared, input_whole) = match &core_built {
        Some(core) if engine == EventsEngine::Core => {
            inputs_of_built::<LiveBroker<'_>, _>(profile, core)?
        }
        _ => inputs_of_built(profile, &built)?,
    };
    let range = profile.range()?;
    let venue = profile.data.default_venue();
    let series = profile.data.resolved_series();
    // The run's SLOTS: a series naming its account is the leg `SYMBOL@account` (decision 0293).
    let symbols: Vec<String> = series.iter().map(|s| s.leg_name()).collect();
    // A symbol the simulator cannot book in the run's one ledger currency (`account.account_currency`, the
    // dollar when absent) is refused before anything is read, unless `account.conversion` names the
    // pair of its quote (decision 0243), which books it at that pair's rate, or its quote is a fiat currency
    // whose pair the run picks on the symbol's venue (amended 2026-12-21): `load_conversions` below picks it, or
    // refuses the run in this guard's words.
    let quotes = crate::run::data_plan::conversion_quotes(profile)?;
    refuse_off_ledger_series(
        profile,
        series.iter().map(|s| (s.venue.as_str(), s.symbol.as_str())).filter(|(v, s)| {
            crate::run::data_plan::quoted_in(&profile.kept, v, s, &quotes).is_none()
        }),
    )?;
    // ...and a coin-margined contract is booked in its settle coin, or refused in words.
    let coin = profile_run_ledger_coin(profile)?;

    // ⚠ THE DATA PRE-FLIGHT, and it is placed here rather than first on purpose. Every refusal
    // above still fires before it, so this lane's existing error ORDER is untouched (the property
    // `run_backtest_over_bars`'s doc calls a contract) — and it cannot change what any profile
    // written before `data.require_coverage`/`data.universe` existed does, because
    // `crate::run::data_plan::enforce` reads NOTHING from the store unless one of them is armed
    // (`exchange.snap_to_properties` is judged on the kept rows the door read).
    //
    // What an armed gate ends: a window with a complete trade tape and no book at all loads,
    // runs to completion and REPORTS FILLS. Nothing between the store and the engine notices —
    // per series both manifests look unremarkable, and `vike_data::find_gaps` is blind to the
    // commonest shape of it by construction (its holes are strictly inside a recorded span, so a
    // window that opens before the tape does has no gap). `crates/vike-data/src/store/coverage.rs`'s
    // module doc carries the measurement.
    //
    // `WARN` reaches the operator through the log AND `TradingRecord::data_warnings`, because the
    // log is the daemon's: over `--addr` the report is all the caller gets, and the strict universe
    // refusal promises `covered` runs "with the finding on the record". The REFUSAL is the return
    // value, which is what a refusal should be.
    //
    // The run's load starts with this first store read (`run_backtest_logged`'s phases).
    let load_from = clock.now_ms();
    let mut data_warnings =
        crate::run::data_plan::enforce(profile, store.as_ref(), "the store this run opened")?;
    for line in &data_warnings {
        tracing::warn!("{line}");
    }
    // The reads below that wait on nothing read before them, named to the store AHEAD
    // (`vike_data::HistoryStore::prefetch`: a sandboxed child asks its hub for all of them at once). Each is still
    // made, and judged, by its own verb in the order below, so this lane's refusals keep their order.
    let mut ahead = crate::run::data_plan::planned_reads(profile, &declared);
    ahead.extend(bar_source::price_reads(profile));
    store.prefetch(&ahead);
    // The strategy's inputs, read and judged before the price lane is: one the store does not cover
    // over the window refuses the run by name (`crate::run::data_plan::load_inputs`). A strategy that
    // declares none reads nothing here and its params carry the empty `vike_simulator::Inputs`.
    let inputs =
        crate::run::data_plan::load_inputs(profile, &declared, store.as_ref(), &mut data_warnings)?;
    // The conversion pairs `account.conversion` names (decision 0243), read and judged the same way: one
    // the store does not cover over the window refuses the run by name. Each then names the symbols it
    // BOOKS, or the run is refused in words for what the booking does not value. A foreign fiat quote no row
    // names has its pair picked on its symbol's venue here (amended 2026-12-21). A profile that names none and
    // needs none reads nothing here and its params carry no conversion.
    let mut conversions = crate::run::data_plan::load_conversions(profile, store.as_ref())?;
    crate::run::data_plan::book_conversions(profile, &mut conversions, coin.is_some())?;
    // A USDT pair a row names on the dollar ledger: every day it has no rate booked 1:1 and listed (decision 0243,
    // amended 2026-11-16; a USDT quote no row names is a dollar and says nothing, amended 2026-12-27). A pair
    // picked on a symbol's own venue is named too (amended 2026-12-21).
    let mut lines = crate::run::data_plan::one_to_one_lines(profile, &conversions)?;
    lines.extend(crate::run::data_plan::picked_lines(profile, &conversions)?);
    for line in lines {
        tracing::info!("{line}");
        data_warnings.push(line);
    }

    let mut equity_log = None;
    // The bar lane's benchmark points (`report.benchmark`), read off its bars before the engine takes them.
    let mut benchmark_points = None;
    // When the engine starts, after each arm's last read.
    let engine_from;
    let mut result = match profile.data.kind {
        ReplayKind::Bar => 'bar: {
            // Both halves of the bar lane live in shared helpers so the walk-forward runner
            // (`crate::walkforward::runner`) builds the SAME engine params and loads the SAME bars.
            // ⚠ Deliberately NOT delegating to `run_backtest_over_bars` below — see its doc: the
            // delegation would reorder this lane's errors.
            let properties_error = Arc::default();
            // One commission and slippage for the run: a portfolio's mounts must charge the same (R1). Read off the
            // build the run made, as its inputs were.
            let costs = match &core_built {
                Some(core) if engine == EventsEngine::Core => {
                    costs_of_built_run::<LiveBroker<'_>, _>(profile, core)?
                }
                _ => costs_of_built_run(profile, &built)?,
            };
            // What the venue's table could not charge, said once a run (`KeptRows::commission_warnings`).
            let chain = profile.data.options.as_ref();
            data_warnings.extend(profile.kept.commission_warnings(&costs, &series, chain));
            let mut params = bar_engine_params(profile, &store, &properties_error, &costs)?;
            params.inputs = inputs;
            params.input_whole = input_whole;
            params.conversions = conversions;
            // A vector run takes the same resolved config and the same bars to the kernel instead of an engine: a
            // search point's from the search's one load (`BarTapes`), a single run's from its own.
            if run_kind == RunEngine::Vector {
                let header = header_commission(&built);
                let benchmark = profile.report.benchmark.as_deref();
                let record = if let Some(tapes) = bar_tapes {
                    let loaded = tapes.bars(profile, &store)?;
                    loaded.report_into(&mut data_warnings);
                    params.funding_schedule = loaded.funding.clone();
                    engine_from = clock.now_ms();
                    benchmark_points = benchmark::points_of(benchmark, &loaded.series);
                    // a search's point: its row is ranked on the bare kernel, no block
                    let series = &loaded.series;
                    super::vector_route::run(profile, &params, &costs, header, series, false)?
                } else {
                    let (bars, funding_schedule, _) =
                        load_profile_bars(profile, &store, cancel, &mut data_warnings)?;
                    params.funding_schedule = funding_schedule;
                    stop_if_cancelled(cancel)?;
                    engine_from = clock.now_ms();
                    benchmark_points = benchmark::points_of(benchmark, &bars);
                    super::vector_route::run(profile, &params, &costs, header, &bars, true)?
                };
                break 'bar record;
            }
            // A run on the core refuses what the core does not carry before the bars load, and holds the strategies it
            // built for the core (`super::core_route::prepare`): what the load adds is judged again after it.
            let core = core_built
                .map(|strategies| super::core_route::prepare(profile, &params, strategies, engine))
                .transpose()?;
            // A search point's bars are the search's, loaded once by its first point (`BarTapes`), here where a run
            // loads its own, so the lane's refusals keep their order.
            if let Some(tapes) = bar_tapes.filter(|_| !profile.is_portfolio()) {
                let loaded = tapes.bars(profile, &store)?;
                loaded.report_into(&mut data_warnings);
                params.funding_schedule = loaded.funding.clone();
                // the core files the search's detail tape as it is held (`super::core_route::run_on_core`, its one copy)
                if core.is_none() {
                    params.granular_by_symbol = loaded.detail.clone();
                }
                crate::run::data_plan::judge_on_own_input(profile, &declared, &mut params)?;
                engine_from = clock.now_ms();
                benchmark_points =
                    benchmark::points_of(profile.report.benchmark.as_deref(), &loaded.series);
                // a point on the core: the search's tagged views, filed with no bar copied, as the bar door's run
                if let Some(prepared) = core {
                    let (series, detail) = (loaded.series.clone(), &loaded.detail);
                    let run =
                        super::core_route::run_on_core(profile, &params, series, detail, prepared);
                    refuse_after_failed_properties(&properties_error)?;
                    break 'bar super::core_route::record::record_of(
                        &mut run?,
                        profile,
                        &params.conversions,
                        params.commission_in_account_currency,
                    )?;
                }
                let series = loaded.series.clone();
                let mut engine = StrategyEngine::new_shared(series, built.remove(0), params);
                let (result, log) = run_bar_engine(profile, &mut engine, logged)?;
                refuse_after_failed_properties(&properties_error)?;
                equity_log = log;
                break 'bar result;
            }
            let (mut bars, funding_schedule, closes) =
                load_profile_bars(profile, &store, cancel, &mut data_warnings)?;
            params.funding_schedule = funding_schedule;
            stop_if_cancelled(cancel)?;
            // Opt-in intrabar detail tape (`data.detail_interval`) — EMPTY unless the key is set,
            // which is the byte-identical no-op. Assigned AFTER the two calls above so this lane's
            // existing error ORDER is untouched (see `run_backtest_over_bars`'s doc on why that
            // order is a contract), and assigned HERE rather than inside `bar_engine_params`
            // deliberately: that factory is shared with `run_backtest_over_bars`, whose caller is
            // a walk-forward window holding a SLICED coarse series. `StrategyEngine::new` buckets
            // a sub-bar by `partition_point(|e| e <= sub.ts) - 1`, so every sub-bar past the last
            // coarse bar lands in the LAST bucket — a whole-range tape against a windowed slice
            // would let the final step of every training window fill against the future. The
            // pairing is refused in `ProfileBacktest::refusals` rather than relied on here, but
            // the wiring is kept where it cannot happen at all.
            params.granular_by_symbol = load_profile_detail_bars(profile, &store)?;
            // ...and the tape judges as the live core's main series does, a shorter input of the run's own symbol
            // becoming it (the owner's rule of 2026-12-09)
            crate::run::data_plan::judge_on_own_input(profile, &declared, &mut params)?;
            stop_if_cancelled(cancel)?;
            engine_from = clock.now_ms();
            if profile.is_portfolio() {
                // A portfolio's mounts over one account, each its own row of the record (`mounts`).
                mounts::in_mount_order(profile, &mut bars);
            }
            benchmark_points = benchmark::points_of(profile.report.benchmark.as_deref(), &bars);
            // `core` steps the same params and bars, in the order the simulator holds them, on the live core instead
            // (`super::core_route`); it keeps no event log. `both` runs the simulator as ever after it, on its own
            // copy of the bars and with its fills mirrored, and answers the CORE's record, the first difference or
            // the agreement named in it (`super::core_route::both`).
            let Some(prepared) = core else {
                let run = run_bar_simulator(profile, bars, closes, built, params, logged)?;
                refuse_after_failed_properties(&properties_error)?;
                equity_log = run.log;
                break 'bar run.record;
            };
            let simulated = (engine == EventsEngine::Both).then(|| bars.clone());
            // each slot's own series, moved whole (no bar copied), its detail tape beside it
            let held = bars.into_iter().map(|(slot, series)| (slot, series.into())).collect();
            let detail = &params.granular_by_symbol;
            let run = super::core_route::run_on_core(profile, &params, held, detail, prepared);
            // a failed read of the tick a strategy reads refuses the run first, whatever the core then said
            refuse_after_failed_properties(&properties_error)?;
            let mut run = run?;
            let (conversions, as_stated) =
                (&params.conversions, params.commission_in_account_currency);
            let mut record =
                super::core_route::record::record_of(&mut run, profile, conversions, as_stated)?;
            if let Some(bars) = simulated {
                stop_if_cancelled(cancel)?;
                params.mirror = true;
                let simulator = run_bar_simulator(profile, bars, closes, built, params, false)?;
                refuse_after_failed_properties(&properties_error)?;
                let fills = simulator.fills.as_deref();
                super::core_route::both::note_parity(&simulator.record, fills, &run, &mut record)?;
            }
            record
        }
        ReplayKind::Tick => {
            // A strategy file's `fill = "close"` has nothing to apply to here: `on_bar` does not fire on
            // this lane, so no order is placed on a bar (an order placed on a tick fills by the tick model).
            // The tick lane adjusts no price, so a series with a split the window's ticks precede is refused in words
            // rather than run on prices the operator said are not the series' (decision 0289).
            refuse_split_ticks(
                profile,
                series.iter().map(|s| (s.venue.as_str(), s.symbol.as_str())),
                range,
            )?;
            // `[data.options]`' legs are booked in dollars at their chain's marks: a coin ledger would read
            // every premium as coin, so the pair is refused. A leg pays the run's commission, as a series
            // does; its commission on the underlying is charged on the table's settling series.
            if let (Some(_), Some(coin)) = (&profile.data.options, &coin) {
                return Err(HarnessError::Data(format!(
                    "[data.options] books its legs in dollars at the chain's marks, and this run is a \
                     {} coin ledger (a coin-margined series of it): settle the legs on a linear series of \
                     the same index (a USDC book's perpetual or spot pair, or another venue's spot pair)",
                    coin.coin
                )));
            }
            // The same costs the bar arm reads (`super::costs`), off the strategy this run built.
            let costs = super::costs::costs_of_built(profile, &*built[0])?;
            // ...and `[data.options]`' legs, which no table charges here (`KeptRows::commission_warnings`).
            let chain = profile.data.options.as_ref();
            data_warnings.extend(profile.kept.commission_warnings(&costs, &series, chain));
            // What a failed read of the strategy's dated tick (`dated_ticks`, under `run.attach_dated_ticks`) is kept
            // in.
            let dated_error = Arc::default();
            let (commission_rate, commission_schedule) = costs.commission.engine_commission();
            let mut commission_underlyings =
                commission_underlyings_for_run(commission_schedule, &series)?;
            if let Some(options) = &profile.data.options {
                commission_underlyings
                    .extend(option_commission_underlyings(options, commission_schedule));
            }
            // Opt-in binary-resolution settlement (G6). Built here (not in `validate`) because it
            // reads the winners sidecar relative to the profile's own directory and cross-checks
            // the run's actual symbols.
            let resolution = profile
                .exchange
                .resolution
                .as_ref()
                .map(|r| resolution_build(r, profile.base_dir.as_deref(), &symbols))
                .transpose()?;
            let (resolution, resolution_end_timestamp) = match resolution {
                Some((src, end)) => (Some(src), end),
                None => (None, None),
            };
            // `[run.sizer]` is refused here as in the bar arm above.
            refuse_run_sizer(profile)?;
            let sizer = None;
            // The same slippage terms the bar arm builds.
            let slip = slippage_terms(&costs)?;
            let mut params = StrategyEngineConfig {
                cash: profile.account.initial_capital,
                // Same label as the bar arm: `replay_ticks` guards its symbols against it.
                account_currency: profile.account.account_currency.clone(),
                commission_rate,
                commission_schedule,
                // Same law as the bar arm: a money amount the run states is the account's money.
                commission_in_account_currency: costs.commission.is_in_account_currency(),
                commission_underlyings,
                // ...and each symbol's venue table by its kept row, as the bar arm reads it.
                fee_schedules: profile.kept.commissions(&costs, &series),
                commission_schedules_in_account_currency: profile
                    .kept
                    .commissions_in_account_currency(
                        &costs,
                        &series,
                        profile.account.account_currency.as_deref(),
                    )?,
                slippage: slip.fraction,
                slippage_amount: slip.amount,
                resolution,
                resolution_end_timestamp,
                // See the bar-mode branch above for the rationale — same field, same converter.
                risk_limits: risk_limits_for(profile),
                // ...and the kept rows' ticks and, under `run.attach_dated_ticks`, the dated records', as the bar arm
                // reads them.
                kept_ticks: profile.kept.ticks(&series),
                market_days: profile.kept.market_days(&series),
                dated_ticks: dated_ticks(profile, &store, &series, &dated_error),
                // Opt-in FIFO queue-position fill (tick lane only — `validate` rejects it on bars).
                // When set, `StrategyEngine::new` builds a `QueueTracker` and `run_ticks` routes
                // resting limits — including tagged maker quotes — through the queue gate, so a quote
                // fills only once a taker trade consumes the size ahead of it. Absent ⇒ `None` ⇒ the
                // frozen simple-crossing fill, byte-identical.
                queue_model: queue_model_kind(&profile.exchange)?,
                queue_seed_depth: profile.exchange.queue_seed_depth.unwrap_or(0.0),
                queue_min_hold_ms: profile.exchange.queue_min_hold_ms.unwrap_or(0),
                // Opt-in ORDER latency (two legs): `order_latency_ms` is the ENTRY leg — every
                // strategy order action reaches the matching engine that late; `fill_latency_ms` is
                // the RESPONSE leg — the strategy LEARNS of a fill that late (its shadow position
                // lags), so it can't react inside the gap. Either > 0 arms the model; both `0` ⇒
                // `None` ⇒ zero-latency, byte-identical.
                latency_model: (profile.exchange.order_latency_ms > 0
                    || profile.exchange.fill_latency_ms > 0)
                    .then(|| {
                        vike_fills::latency::LatencyModelKind::constant(
                            profile.exchange.order_latency_ms.saturating_mul(1_000_000),
                            profile.exchange.fill_latency_ms.saturating_mul(1_000_000),
                        )
                    }),
                // Equity-curve density (see `ProfileReport::equity_sample_every`): absent ⇒
                // `ByTime`, one close a step and the whole path's drawdown (decision 0078's
                // amendment of 2026-11-20); `1` ⇒ the per-tick curve a tick run kept before.
                // `validate` already rejected it in bar mode.
                equity_sampling: profile.report.equity_sampling(profile.run.equity_interval_ms()),
                // `timeframes` is deliberately absent: `validate` refuses it on this lane.
                // ⚠ `cash_gate` is refused on this lane too (`validate`), so the value forwarded
                // here is always `false` and `run_ticks` would not read it anyway — the gate is
                // `StrategyEngine::run`'s bar step alone. It is assigned rather than omitted so
                // `crates/vike-backtest/tests/engine_cfg_reaches_the_engine.rs` keeps REQUIRING it at
                // both sites: an exemption row would stop checking this field here forever, and
                // forwarding a constant `false` costs nothing.
                cash_gate: profile.exchange.cash_gate,
                // `in_bar` likewise: refused on this lane (`validate`), forwarded (always every rule
                // off) so the gate keeps requiring it at both sites; `run_ticks` reads none of it.
                in_bar: profile.exchange.in_bar.unwrap_or_default(),
                // The law a tagged plain limit fills by, as the bar arm resolves it (a maker's lane).
                quotes_maker: quotes_maker(profile.exchange.quotes, profile.law_strategy()).0,
                closed_trades: profile.report.closed_trades_statistics.then(|| TradeClosedTerms {
                    options: TradeClosedLedgerOptions {
                        whole_entry_commission: profile.report.whole_entry_commission,
                    },
                    risk_free_rate: profile.report.risk_free_rate.unwrap_or(DEFAULT_RISK_FREE_RATE),
                }),
                // ...and `decide` for the SAME two reasons, spelled once next to its twin:
                // `"simultaneous"` is refused on this lane (`refusals`), so the value forwarded
                // here is always `DecideMode::Sequential` and `run_ticks` reads neither field
                // anyway — and it is assigned rather than omitted so the gate above keeps
                // REQUIRING it at both sites instead of taking a permanent exemption row.
                decide: super::profile::decide_mode(profile.run.decide.as_deref())?,
                maint_margin: profile.risk.maint_margin,
                liquidation_buffer: profile.risk.liquidation_buffer,
                venue_style_liquidation: profile.risk.venue_style_liquidation,
                volume_limit: profile.exchange.volume_limit,
                max_open_positions: profile.risk.open_positions_max,
                max_open_long: profile.risk.open_long_max,
                max_open_short: profile.risk.open_short_max,
                multiplier: profile.account.multiplier,
                multipliers: profile
                    .account
                    .multipliers
                    .iter()
                    .map(|(k, v)| (k.clone(), *v))
                    .collect(),
                // A coin ledger's contract values (`profile_run_ledger_coin`); empty for every other run.
                contract_values: coin.map(|c| c.values).unwrap_or_default(),
                // ...and which count their prints' volume in the coin (`coin_volume`: none today), or the
                // refusal of the volume keys over prints whose unit only a row states.
                coin_volume: coin_volume(profile, ReplayKind::Tick, slip.impact.is_some())?,
                // The spot account, as the bar arm states it.
                cash_symbols: super::profile::cash_symbols(
                    profile.account.margin_mode,
                    &profile.data.resolved_series(),
                )?,
                leverage: profile.risk.leverage_max.filter(|_| profile.run.clamp_to_leverage),
                clamp_to_leverage: profile.run.clamp_to_leverage,
                max_mount_leverage: profile.risk.mount_leverage_max,
                // ...and the trading-status schedule, as the bar arm hands it over
                trading_status: profile.trading_status_points()?,
                not_active_policy: profile.not_active_policy.unwrap_or_default(),
                settlement_period_ms: profile.account.settlement_period_ms,
                session_gate: profile.exchange.session_gate,
                sizer,
                // See `ProfileExchange::emulator_release_stops`'s doc: the harness default is `false`
                // (matching `StrategyEngineConfig::default()`), and this is the second of the two
                // construction sites that must assign it for a profile's explicit `true` to reach
                // the engine.
                emulator_release_stops: profile.exchange.emulator_release_stops,
                // The declared warm-up FLOOR (`data.warmup`), assigned on BOTH lanes because
                // `run_ticks` gates on the same expression `run` does — its index counts the seed
                // bars it has closed (the owner's В3), so `warmup = "200bars"` means 200 of them here.
                // `ProfileData::warmup_steps` refuses a DURATION spelling on this lane.
                warmup: profile.data.warmup_steps()?,
                ..Default::default()
            };

            // Opt-in depth-capped fill model (`fill_model = "l2book"`): a resting order fills only up
            // to the DISPLAYED book depth (insufficient depth ⇒ it rests), vs the default L1
            // spread-crossing model (fills the full size at the quote). Resolved STRICTLY by
            // `fill_model_kind` — absent ⇒ `Tick`, an unknown spelling is a Validation
            // error (already caught by `validate` at load), never a silent optimistic-`Tick`
            // fallback. The tick-replay loader respects an explicit `L2Book` choice and forces
            // `Tick` otherwise, so assigning the resolved `Tick` default here is byte-identical.
            params.fill_model = fill_model_kind(&profile.exchange)?;
            // The inputs, read as of each tick (`StrategyEngineConfig::inputs`).
            params.inputs = inputs;
            params.input_whole = input_whole;
            // The conversion pairs, a rate as of each fill (`StrategyEngineConfig::conversions`).
            params.conversions = conversions;

            // The `market_impact` model on the TICK lane too (see the slippage block of `validate`
            // for why the tick lane is not refused it): the SAME terms the bar arm assigns, so the two
            // lanes cannot hold differently-configured models; which TERMS each fill is charged is
            // decided per fill by `crates/vike-simulator/src/engine/sim_broker/slippage.rs`'s
            // `impact_lane`, not here.
            if let Some((model, window)) = slip.impact {
                params.impact = Some(model);
                params.impact_window = window;
            }
            // The funding schedule on the TICK lane too: each instant is charged on the symbol's
            // first tick at or after it, on the position held then (`StrategyEngineConfig::funding_schedule`).
            // No bars: the holes are judged over the profile's range (an empty slice).
            for s in &series {
                let (venue, symbol) = (s.venue.as_str(), s.symbol.as_str());
                let store = store.as_ref();
                if let Some(charges) = funding_for_series(
                    profile.run.attach_funding,
                    store,
                    venue,
                    symbol,
                    range,
                    &[],
                    &mut data_warnings,
                )? {
                    params.funding_schedule.push((s.leg_name(), Arc::new(charges)));
                }
            }
            // `[data.options]`' legs: their chain's priced rows as events, their contracts settled at
            // expiry against the table's underlying, each at its catalog's units (`options`' module doc).
            // Absent: nothing read, nothing set, byte-identical.
            let derived =
                match options::load_option_legs(profile, &store, range, &mut data_warnings)? {
                    Some(legs) => {
                        let specs = legs.specs;
                        // A leg charged its venue's option commission on the underlying pays the venue's delivery
                        // commission at its expiry too (`vike_venues::option_delivery_fee_for`).
                        if let Some(options) = &profile.data.options {
                            let on_underlying = |leg: &String| {
                                params.commission_underlyings.iter().any(|(o, _)| o == leg)
                            };
                            params.delivery_fees = specs
                                .iter()
                                .filter(|(leg, _)| on_underlying(leg))
                                .filter_map(|(leg, spec)| {
                                    vike_model::Venue::from_word(&options.venue)
                                        .and_then(|v| {
                                            vike_venues::option_delivery_fee_for(v, spec.expiry_ms)
                                        })
                                        .map(|commission| (leg.clone(), commission))
                                })
                                .collect();
                        }
                        params.option_specs = Some(Box::new(move |symbol: &str| {
                            specs
                                .iter()
                                .find(|(leg, _)| leg == symbol)
                                .map(|(_, spec)| spec.clone())
                        }));
                        params.multipliers.extend(legs.multipliers);
                        legs.events
                    }
                    None => Vec::new(),
                };

            let config = TickReplayConfig {
                venue: venue.clone(),
                // both as written: the config adds the traded references itself (`resolved_series`)
                symbols: profile.data.symbols.clone(),
                series: (!profile.data.series.is_empty()).then(|| profile.data.series.clone()),
                range,
                seed_bar_interval_ms: profile.run.seed_bar_interval_ms,
                // a trade-count word (`"60t"`, decision 0315) seeds its bars from the tape's trades
                seed_bar_count: vike_marketdata::interval::count_of(&profile.data.interval),
                params,
                snap_to_properties: profile.exchange.snap_to_properties,
                // Opt-in feed-latency delivery (tick lane only — `validate` rejects it on the bar
                // lane). Absent = `false` = today's venue-ordered replay, byte-identical.
                feed_latency: profile.run.feed_latency,
                // What the strategy hears beside its market, as live (tick lane only: `validate`
                // rejects each on the bar lane). Absent: nothing more is heard, byte-identical.
                reference: profile.data.reference.clone(),
                mark: profile.data.mark.clone(),
                feed_status: profile.data.feed_status,
            };

            stop_if_cancelled(cancel)?;
            // One strategy: a portfolio is refused on this lane (`ProfileBacktest::mount_refusals`).
            let strategy = built.remove(0);
            let (result, tape_ready) =
                replay_ticks_kept(store, strategy, config, &profile.kept, derived, tapes, clock)
                    .map_err(HarnessError::from)?;
            engine_from = tape_ready;
            refuse_after_failed_properties(&dated_error)?;
            result
        }
    };
    let engine_to = clock.now_ms();
    benchmark::attach(&mut result, benchmark_points);
    data_warnings.append(&mut result.data_warnings);
    result.data_warnings = data_warnings;
    let ms = |from: i64, to: i64| u64::try_from(to.saturating_sub(from)).unwrap_or(0);
    let phases = RunPhasesWire {
        load_ms: ms(load_from, engine_from),
        engine_ms: ms(engine_from, engine_to),
        report_ms: 0,
    };
    Ok((result, equity_log, phases))
}

/// The series `built` (the run's strategies, for the engine `B` that steps them) read by name beside their bars
/// (decision 0271), and whether they are read whole: a portfolio's mounts' (`ProfileBacktest::mount_inputs`), else the
/// one strategy's, whole when its file is backtest-only (decision 0271's amendment of 2026-11-14).
fn inputs_of_built<B: OrderBroker, S: Strategy<B> + ?Sized>(
    profile: &ProfileBacktest,
    built: &[Box<S>],
) -> Result<(Vec<String>, bool), HarnessError> {
    if profile.is_portfolio() {
        return profile.mount_inputs(built);
    }
    let whole = profile.one_strategy()?.source.as_ref().is_some_and(|s| s.backtest_only);
    Ok((built.iter().flat_map(|s| (**s).inputs()).collect(), whole))
}

/// The commission the run's strategy itself states (`vike_model::Strategy::commission_stated`, its file header's),
/// which a vector run's `percent_of_equity` size reserves as an event run's does; none where it states none.
fn header_commission<B: OrderBroker, S: Strategy<B> + ?Sized>(built: &[Box<S>]) -> Commission {
    let stated = built.first().and_then(|strategy| (**strategy).commission_stated());
    stated.map_or(Commission::None, Commission::Schedule)
}

/// The run's one commission and slippage off `built` (its strategies, for the engine `B` that steps them): a
/// portfolio's, which every mount must charge (`ProfileBacktest::mount_costs`), else the one strategy's
/// (`super::costs::costs_of_built`).
fn costs_of_built_run<B: OrderBroker, S: Strategy<B> + ?Sized>(
    profile: &ProfileBacktest,
    built: &[Box<S>],
) -> Result<vike_model::Costs, HarnessError> {
    if profile.is_portfolio() {
        return profile.mount_costs(built);
    }
    super::costs::costs_of_built(profile, &*built[0])
}

/// The bar arm's run on the simulator over `bars`, held in its engine's order (a portfolio's in mount order): a
/// portfolio's mounted engine and its record with each mount's row, else the one strategy's over `bars` and a
/// trade-count run's `closes` (decision 0315; a portfolio refuses the word). Beside the record: its event log when
/// `logged`, and every fill it booked when `params.mirror` asked for them (`run.events = "both"`).
fn run_bar_simulator(
    profile: &ProfileBacktest,
    bars: Vec<(String, Vec<Bar>)>,
    closes: BarCloses,
    mut built: Vec<Box<dyn Strategy<vike_simulator::OrderBrokerSimulator>>>,
    params: StrategyEngineConfig,
    logged: bool,
) -> Result<SimulatorBarRun, HarnessError> {
    if profile.is_portfolio() {
        let mut engine = mounts::mounted_engine(profile, bars, built, params);
        let (mut record, log) = run_bar_engine(profile, &mut engine, logged)?;
        record.mounts = Some(mounts::mount_rows(profile, engine.mount_reports(), &record));
        return Ok(SimulatorBarRun { record, log, fills: engine.core.mirror_fills.take() });
    }
    let series = held_series(bars, closes);
    let mut engine = StrategyEngine::new_shared(series, built.remove(0), params);
    let (record, log) = run_bar_engine(profile, &mut engine, logged)?;
    Ok(SimulatorBarRun { record, log, fills: engine.core.mirror_fills.take() })
}

/// What [`run_bar_simulator`] hands back: the record, its event log when `logged`, its fills when mirrored.
struct SimulatorBarRun {
    record: TradingRecord,
    log: Option<super::equity_log::EquityLog>,
    fills: Option<Vec<Fill>>,
}

/// Run a bar `engine` of `profile` (one strategy's, or a portfolio's mounted one) and, when `logged`, its event
/// log beside the record. The log only records: the run is the same run, logged or not.
fn run_bar_engine<S: Strategy<vike_simulator::OrderBrokerSimulator>>(
    profile: &ProfileBacktest,
    engine: &mut StrategyEngine<S>,
    logged: bool,
) -> Result<(TradingRecord, Option<super::equity_log::EquityLog>), HarnessError> {
    let start = logged.then(|| engine.core.start_ledger_log());
    let result = run_engine(engine);
    let log = start.and_then(|s| super::equity_log::record(profile, &engine.core, s, &result));
    Ok((result, log))
}

/// [`run_backtest`]'s BAR lane over bars the CALLER already holds — the seam a walk-forward window
/// needs, and the reason the search apparatus can be reused per window at all.
///
/// # Why this exists
///
/// Every candidate a search evaluates goes through `crate::search::paramscan`'s `point_row`, which runs
/// [`run_backtest`]'s body over the profile's whole range (its bars loaded once per search, `BarTapes`). A
/// walk-forward window needs the opposite: score each candidate on
/// the TRAIN slice it is already holding. It cannot express that slice as a store range either,
/// because [`crate::walkforward::walk_forward_strategy`] splits by INDEX and deliberately reads no
/// `Bar.ts` at all — asking it for a range would mean teaching it a calendar it is built to avoid.
///
/// What this removes is the LOAD, not the store: `bar_engine_params` still takes it, because a run under
/// `run.attach_dated_ticks` that does not snap reads the strategy's dated tick from it (`dated_ticks`), and only when
/// the strategy asks, so the per-candidate cost of this path is the engine run and nothing else.
///
/// # ⚠ Why [`run_backtest`]'s bar arm does NOT delegate here
///
/// It would reorder that lane's errors. `run_backtest` resolves the strategy FIRST, before it ever
/// touches the store, so a bad strategy name on a bar profile fails before a store failure can. A
/// delegating arm would have to load the bars before calling this, inverting that pair. The three
/// lines are assembly over shared helpers — `ProfileStrategy::build`, `bar_engine_params`,
/// `StrategyEngine::new` — not a second implementation of anything, and `run_backtest` staying
/// byte-identical is what lets the walk-forward work claim it moved no existing number.
///
/// `properties_error` is the caller's so that it can outlive this run: a walk-forward passes one for
/// the whole walk, because a window's search keeps a failed candidate only as a `NaN`, and only the
/// slot can say that candidate lost to a failed read rather than to the others.
///
/// `conversions` are the pairs `account.conversion` names (decision 0243), loaded, judged and booked by
/// the caller with its bars over the whole range they were cut from (`crate::run::data_plan::load_conversions`
/// and `book_conversions`, as [`run_backtest`] does): each symbol a pair books is booked at its rate here,
/// by the simulator's one rule. Empty for a caller that loaded none, and then a profile naming a pair is
/// refused, never run at par.
///
/// `bars` are a `Vec<Bar>` per series or a view of bars the caller holds once for many runs
/// (`vike_marketdata::BarSeriesShared`, a window's): the simulator copies neither, and the core copies a view
/// narrower than its series once (a core history is a prefix of its buffer: `BarSeriesShared::into_buffers`).
///
/// `vector_block` is whether a vector run's answer carries the closed-trade block the profile asks for
/// (`super::vector_route::run`'s `block`): `false` for a search's point (a window's candidate,
/// `crate::search::paramscan::grid`'s `point_row_over_bars`) and a combinatorial path's group, whose steps carry none.
/// An event run builds the block whenever the profile asks.
///
/// `run.events = "core"` runs on the core (`super::core_route`): the core's strategy alone is built, the guards below
/// read off it, then [`run_backtest`]'s core arm over these bars (`super::core_route::prepare`, `run_on_core`,
/// `record_of`), so a run over held bars on the core is the bar door's run on the core of the same bars. `both`, one
/// run on two engines, is refused here by the door that holds the bars ([`held_bars_door`]): each such door runs
/// many.
pub(crate) fn run_backtest_over_bars(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    bars: Vec<(String, impl Into<vike_marketdata::BarSeriesShared>)>,
    funding: &[(String, Arc<Vec<FundingRatePoint>>)],
    conversions: &[vike_execution::ConversionSeries],
    properties_error: &Arc<OnceLock<String>>,
    vector_block: bool,
) -> Result<TradingRecord, HarnessError> {
    // A vector run over held bars (a walk-forward's window, a search's point): refused first by what it does not
    // carry (a point's own params can state a size the kernel has none of) and by a file with no vector export.
    let run_kind =
        super::vector_route::engine_at(profile.run.engine.as_deref(), profile, EventsDoor::Bars)?;
    if run_kind == RunEngine::Vector {
        profile.one_strategy()?.build_vector()?;
    }
    let events = match profile.events_engine()? {
        EventsEngine::Both => {
            let door = held_bars_door(profile);
            return Err(RefusalBacktestProfile::RunEventsBothOneRun { door }.into());
        }
        events => events,
    };
    let bars: Vec<(String, vike_marketdata::BarSeriesShared)> =
        bars.into_iter().map(|(slot, series)| (slot, series.into())).collect();
    if events == EventsEngine::Core {
        // the core's strategy alone, never the simulator's (`super::core_route`'s module doc)
        let strategy = profile.one_strategy()?.build_core(events)?;
        let (params, _) = held_bars_params::<LiveBroker<'_>, _>(
            profile,
            store,
            &*strategy,
            &bars,
            funding,
            conversions,
            properties_error,
        )?;
        let benchmark_points = benchmark::points_of(profile.report.benchmark.as_deref(), &bars);
        let prepared = super::core_route::prepare(profile, &params, vec![strategy], events)?;
        let run = super::core_route::run_on_core(profile, &params, bars, &[], prepared);
        // a failed read of the tick a strategy reads refuses the run first, whatever the core then said
        refuse_after_failed_properties(properties_error)?;
        let (conversions, as_stated) = (&params.conversions, params.commission_in_account_currency);
        let mut result =
            super::core_route::record::record_of(&mut run?, profile, conversions, as_stated)?;
        benchmark::attach(&mut result, benchmark_points);
        return Ok(result);
    }
    let strategy = profile.one_strategy()?.build()?;
    let (params, costs) = held_bars_params(
        profile,
        store,
        &*strategy,
        &bars,
        funding,
        conversions,
        properties_error,
    )?;
    let benchmark_points = benchmark::points_of(profile.report.benchmark.as_deref(), &bars);
    let mut result = if run_kind == RunEngine::Vector {
        let header = strategy.commission_stated().map_or(Commission::None, Commission::Schedule);
        super::vector_route::run(profile, &params, &costs, header, &bars, vector_block)?
    } else {
        run_engine(&mut StrategyEngine::new_shared(bars, strategy, params))
    };
    refuse_after_failed_properties(properties_error)?;
    benchmark::attach(&mut result, benchmark_points);
    Ok(result)
}

/// The door a run over held bars came in at ([`run_backtest_over_bars`]), by the table its profile carries: every
/// run a permutation test makes keeps its `[permutation]`, every run of a walk its `[walkforward]`, and a sweep's
/// point neither.
fn held_bars_door(profile: &ProfileBacktest) -> EventsDoor {
    match (&profile.permutation, &profile.walkforward) {
        (Some(_), _) => EventsDoor::Permutation,
        (None, Some(_)) => EventsDoor::WalkForward,
        (None, None) => EventsDoor::Sweep,
    }
}

/// What [`run_backtest_over_bars`] reads off the run's one `strategy` (built for the engine `B` that steps it) before
/// it runs, in its refusal order: a strategy reading an input refused, a profile naming a conversion pair its caller
/// loaded none of refused, the held `bars` judged against the ledger, then the run's costs and its resolved
/// configuration over the caller's `funding` and `conversions`.
fn held_bars_params<B: OrderBroker, S: Strategy<B> + ?Sized>(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    strategy: &S,
    bars: &[(String, vike_marketdata::BarSeriesShared)],
    funding: &[(String, Arc<Vec<FundingRatePoint>>)],
    conversions: &[vike_execution::ConversionSeries],
    properties_error: &Arc<OnceLock<String>>,
) -> Result<(StrategyEngineConfig, vike_model::Costs), HarnessError> {
    // This door holds bars and loads no input (decision 0271), so a strategy reading one is refused.
    crate::run::data_plan::refuse_unplanned_inputs(
        &strategy.inputs(),
        "a run over bars it was handed (a walk-forward window, a search over held bars)",
    )?;
    // ...and books the conversion pairs its caller loaded (decision 0243): a profile naming one that
    // reached here with none is refused.
    if conversions.is_empty() {
        crate::run::data_plan::refuse_unplanned_conversions(
            &profile.account.conversion,
            "a run over bars it was handed (a walk-forward window, a search over held bars)",
        )?;
    }
    // Each held series' venue is its profile series' (the bars were loaded from them, by symbol).
    let series = profile.data.resolved_series();
    let default_venue = profile.data.default_venue();
    // A held series is keyed by its SLOT, a series naming its account by its leg's name (decision 0293):
    // its venue and the symbol its quote is read off are the profile series'.
    let held: Vec<(&str, String)> = bars
        .iter()
        .filter(|(slot, _)| !crate::run::data_plan::books(conversions, slot))
        .map(|(slot, _)| {
            series
                .iter()
                .find(|s| s.leg_name() == *slot)
                .map_or((default_venue.as_str(), slot.clone()), |s| {
                    (s.venue.as_str(), s.symbol.clone())
                })
        })
        .collect();
    refuse_off_ledger_series(profile, held.iter().map(|(v, s)| (*v, s.as_str())))?;
    // The caller holds the bars and not their venue: `bar_engine_params` reads the profile's series for
    // a coin ledger's values, and refuses what it cannot book there. `funding` is the schedule the
    // caller's `load_profile_bars` produced with those bars (empty when it attached none).
    let costs = super::costs::costs_of_built::<B, S>(profile, strategy)?;
    let mut params = bar_engine_params(profile, store, properties_error, &costs)?;
    params.funding_schedule = funding.to_vec();
    params.conversions = conversions.to_vec();
    Ok((params, costs))
}

/// Run a bar `engine`: a trade-count series through `StrategyEngine::run_counted` (decision 0315), every other
/// through `StrategyEngine::run`.
pub(crate) fn run_engine<S: Strategy<vike_simulator::OrderBrokerSimulator>>(
    engine: &mut StrategyEngine<S>,
) -> TradingRecord {
    if engine.is_counted() { engine.run_counted() } else { engine.run() }
}

/// One series' funding for a run, both lanes (a Studio run is a profile run too, written by
/// `vike_studio_core::studio_profile`): `None` when the run does not attach funding to it
/// (`attach_funding` is `run.attach_funding`: only `true` attaches, absent is OFF, [`attaches_funding`])
/// or the store holds none for it in the window, which is a report line saying how to fetch it or
/// run without it on purpose; else its charges, any hole in the series a report line too. `price`
/// is the series' bars, the window its holes are judged over (`&[]` on a tick lane: the profile's range).
fn funding_for_series(
    attach_funding: Option<bool>,
    store: &(dyn HistoryStore + Send + Sync),
    venue: &str,
    symbol: &str,
    range: vike_data::TimestampRange,
    price: &[Bar],
    data_warnings: &mut Vec<vike_analytics::record::DataWarning>,
) -> Result<Option<Vec<FundingRatePoint>>, HarnessError> {
    if !attaches_funding(attach_funding) {
        return Ok(None);
    }
    let Some((charges, gaps)) = attach_funding_series(store, venue, symbol, range, price)? else {
        let symbol = symbol.to_string();
        let note = if names_a_perpetual(venue, &symbol) {
            NoteBacktestData::NoFundingPerpetual { symbol, venue: venue.to_string() }
        } else {
            NoteBacktestData::NoFundingAttached { symbol }
        };
        data_warnings.push(vike_analytics::record::DataWarning::of(&note));
        return Ok(None);
    };
    data_warnings.extend(gaps);
    Ok(Some(charges))
}

/// Load the stored market funding rates for `(venue, symbol)` and turn them into what the run reads:
/// the engine's charges (`funding::funding_charges`, each at its own instant and the venue's own accrual,
/// [`FundingAccrual::of_venue`]) and the report lines naming any hole in the series inside the run's
/// window, `price`'s span (`funding::funding_gaps`). The rates are the `kind=perp_metrics` rows carrying a
/// `funding_rate` (decision 0328; `vike_data::perp_metrics_log::funding_rows`, one per timestamp, each field
/// from the row that sets it), with the venue's published price as `mark` when it gave one. An empty or
/// absent series answers `None` (the caller warns, never errors).
fn attach_funding_series(
    store: &(dyn HistoryStore + Send + Sync),
    venue: &str,
    symbol: &str,
    range: vike_data::TimestampRange,
    price: &[Bar],
) -> Result<Option<FundingRateSeries>, HarnessError> {
    let origin = vike_data::series_origin(StoreKindId::PerpMetrics, venue)
        .map_err(|r| HarnessError::Data(r.rendered()))?;
    let rows = store
        .scan_perp_metrics(origin, symbol, range)
        .map_err(|e| HarnessError::store_read(&e, e.to_string()))?;
    // One point per settlement, ts-ascending (the store's contract, which the engine's schedule relies on):
    // the merged rows carrying a rate.
    let points: Vec<(i64, f64, Option<f64>)> = vike_data::perp_metrics_log::funding_rows(&rows)
        .iter()
        .filter_map(|r| r.funding_rate.map(|rate| (r.ts, rate, r.mark)))
        .collect();
    if points.is_empty() {
        tracing::warn!(
            venue,
            symbol,
            "run.attach_funding is on but the stored `funding` series is empty/absent — no \
             funding is charged for this series"
        );
        return Ok(None);
    }
    let charges = funding::funding_charges(&points, FundingAccrual::of_venue(venue));
    // Holes are judged over the bars the run replays, or (the tick lane, no bars) the profile's range.
    let ts: Vec<i64> = points.iter().map(|&(ts, ..)| ts).collect();
    let window = match (price.first(), price.last()) {
        (Some(first), Some(last)) => Some((first.timestamp, last.timestamp)),
        _ => range.start.zip(range.end),
    };
    let gaps =
        window.map_or_else(Vec::new, |(from, to)| funding::funding_gaps(symbol, &ts, from, to));
    Ok(Some((charges, gaps)))
}

/// `risk_limits_for` needs no store at all — a plain trait-only test
/// still proves the struct-level half of the byte-identical-default claim: absent `[risk]` maps
/// to `None`, present maps to the SAME `ProfileRisk::to_risk_limits` conversion the field-level
/// `run::profile` tests already pin. The behavioral half (a real `OrderBrokerSimulator` denial) lives in
/// `tests/harness_risk_wiring.rs`, which needs only a fixture `HistoryStore`, not `HistoryStoreDataFusion`.
#[cfg(test)]
mod risk_limits_for_tests;

/// `refuse_ragged_series` needs no store at all — a plain trait-only test (no
/// `HistoryStoreDataFusion`) still proves this guard, unlike the store-backed `tests` module below.
#[cfg(test)]
mod align_tests;

/// A symbol whose name states another fiat quote is refused before the engine is built: the tests
/// need a store (a bar and a tick series), so they sit beside `tests` rather than with the
/// store-free guards above.
#[cfg(test)]
mod foreign_quote_tests;

// `refuse_inverse_contracts` at the doors a profile reaches, and the worked numbers behind it.
#[cfg(test)]
mod inverse_contract_tests;

// A backtest of each FX venue's symbol on its stored bars and ticks, with no venue session (owner 2026-11-14).
#[cfg(test)]
mod fx_stored_data_tests;

// The operator's share splits: a series adjusted across one, one left as it is, the report line and the tick refusal
// (decision 0289).
#[cfg(test)]
mod split_tests;

// A trade-count run (`"60t"`) over a stored tape: the law's bars whatever the window, a burst, a walk's windows and
// the refusals (decision 0315).
#[cfg(test)]
mod count_bars_tests;

// The strategy's stated commission and slippage, charged where the run states none (decision 0269).
#[cfg(test)]
mod stated_costs_tests;

// A strategy's failures reach the run's record and its report (`vike_model::Strategy::failures`).
#[cfg(test)]
mod strategy_failures_tests;

// A bar run's benchmark (`report.benchmark`) on its record and in its report.
#[cfg(test)]
mod benchmark_tests;

// A run over held bars (`run_backtest_over_bars`) on the core, and `both` refused there.
#[cfg(test)]
mod held_bars_tests;

// Every test here builds a concrete `HistoryStoreDataFusion` fixture from the `vike-store` dev-dependency;
// the library itself compiles `run_backtest` against the seam and links no engine.
#[cfg(test)]
mod tests;
