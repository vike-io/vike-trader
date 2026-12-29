//! **`[run] events = "both"`**: the simulator and the core over the same bars, params and strategies, and the first
//! place their answers differ ([`compare`], said by [`note_parity`]).
//!
//! The run's answer is the CORE's record (the core-route plan's D9: in a gap the core is right) and one line more: the
//! first difference ([`NoteBacktestEvents::EnginesDiffer`]) or the agreement ([`NoteBacktestEvents::EnginesAgree`]),
//! each with what each engine booked and what was not compared ([`NoteBacktestEventsUncompared`]). The simulator's run
//! is read for this comparison alone. [`compare`] reads what both sides carry, in this order, and keeps the first value
//! they differ on with both values and where it is ([`EventsDifference`], its kinds [`EventsCompared`]):
//!
//! 1. the fills, each side's by time, then by symbol (one symbol's keep the order its engine booked them): the
//!    simulator's as its engine booked them (its fill mirror, `vike_simulator::StrategyEngineConfig::mirror`), the
//!    core's as its paper books captured them ([`CoreRun::fills`]): time, symbol, side, size, price, commission, maker, mode;
//! 2. the rows of the records' closed-trade blocks, each side's sorted by symbol, entry and exit time, side, quantity,
//!    the two prices and the net (a total order: rows equal on their times keep no engine's own order): the entry's
//!    time and price, the exit's, the quantity signed by its side, the net. Neither record holding a block (a run with
//!    `report.closed_trades_statistics` off) is said in the counts;
//! 3. the equity curve: its length, then each point's time and value;
//! 4. the final equity, the commissions paid and the funding paid;
//! 5. how many round trips, then each symbol's P&L: its round trips' (`TradingRecord::trades`) summed exactly
//!    (`vike_math::summation::exact_sum`, so the order a record lists them in does not count), then its slot's
//!    (`TradingRecord::per_symbol_pnl`, before commission on both engines, a run of one slot's too);
//! 6. how many of the strategy's hook calls failed;
//! 7. how many orders each engine dropped (the simulator's dropped orders; every order the core denied,
//!    `super::record`'s `denied_total`, every order its books rejected, [`CoreRun::rejections_total`], and every order
//!    no bar is left to fill, [`CoreRun::dropped_at_end`], which the simulator does not list yet), then the
//!    dropped orders, each side's in one total order (time, symbol, refusal): each the core kept against an equal one
//!    of the simulator's, and each of the simulator's against an equal one the core kept. A refusal is its id: one
//!    order each engine refuses by its own catalog's id is a difference. ⚠ The core keeps only its newest denials and
//!    its newest rejections (as many of each), and neither record names an order by an id both engines share or says
//!    which kind the simulator's drop is: past either cap, a simulator's drop made at or before `super::record`'s
//!    `drops_cut_until` (the later of the oldest kept denial's and the oldest kept rejection's times, of each list
//!    cut) that matches none the core kept may be one the core cut, so it is counted alone
//!    ([`NoteBacktestEventsUncompared::KindsCut`]). Every drop the core kept is compared. The first drop one side
//!    holds no equal of is named at the core's place, against the other side's lone drop at its time and symbol, else
//!    as lacking there.
//!
//! Two figures are the same when they are equal or carry the same bits (`-0.0` is `0.0`, a NaN is itself): nothing is
//! read within a tolerance. An entry one side lacks is named at the shorter side's length by its first kind, that
//! side's value [`NoteBacktestEventsValue::Lacking`]. A record with nothing to read where it must carry something (no
//! backtest counters, no fill mirror, times not aligned with what they stamp) is refused
//! ([`RefusalBacktestProfile::RunEventsBothUnread`]), never compared as zero.
//!
//! # Declared differences
//!
//! Each rule the two engines were declared to differ on (the simulator move-out inventory's 3b rows, the four the
//! core-route plan's B14 adds, the pilots' and the paper laws' residuals) and what `both` names first on a profile
//! that reaches it on the core: a test of `crates/vike-backtest/tests/events_core/declared.rs` (named below by its
//! function), or the key that refuses it on the core (`super::knobs`'s `CORE_UNBUILT` and its `[exchange]` paths,
//! held by `crates/vike-backtest/src/run/core_route/knobs_tests.rs`'s `every_unbuilt_knob_is_refused_by_its_key` and
//! `every_exchange_key_the_paper_book_does_not_honour_is_refused_by_its_path`). A row whose test finds the engines
//! agree is CLOSED for the shape it runs. In every open row the core is right (the owner's ruling of 2026-12-28): none
//! is fixed in the simulator.
//!
//! | Row | Rule | What `both` names first | Class | Pinned by, or refused by |
//! |---|---|---|---|---|
//! | A4 | the stop verb (`exchange.emulator_release_stops` false, its default) | agree | closed | `a4_a_resting_stop_fills_at_its_trigger_on_both_engines`; `true`: the key `exchange.emulator_release_stops` |
//! | A5 | a trailing order placed on a bar | agree | closed | `a5_a_trailing_exit_placed_on_a_bar` (one placed on a fill: residual E1) |
//! | A7 | order events | agree: not compared | uncompared | `a7_order_events_are_not_compared` |
//! | A14 | modify | agree | closed | `a14_a_modified_limit_fills_at_its_new_price_on_both_engines` |
//! | B2 | when an emulated order works | agree | closed for an iceberg its first bar fills whole | `b2_an_iceberg_is_worked_on_both_engines` |
//! | B4 | a reduce-only order with nothing to reduce (pilot C2, residual E2) | denials #0: the simulator's 1, the core's 0; each of the simulator's drops `backtest.order.reduce_only_no_position` (the pilot's re-run on the CI box's history of 2026-12-28: 8 and 42 of them, the core's 0) | open | `b4_a_reduce_only_exit_with_nothing_to_reduce_is_a_drop_on_the_simulator_alone` |
//! | B5 | a held release, by time | agree: both release it at the first step at or past its time and fill it at the next bar's open (the core judges a held order at its run's steps, `crates/vike-core/src/runtime/cold/held_release.rs`'s module doc; it had released one between two steps and filled it at the open of the bar its release fell inside, a price from before it) | closed | `b5_a_market_order_held_by_time_fills_at_the_open_after_its_release_on_both_engines` |
//! | B5 | a held release, by price | agree: both release it at the first bar close at or past its time that meets it and fill it at the next bar's open; one never met stays held and the run ends (the core's run had not ended) | closed | `b5_a_market_order_held_by_price_fills_after_the_first_close_that_meets_it_on_both_engines`, `b5_a_market_order_held_by_a_price_never_met_ends_the_run_held_on_both_engines` |
//! | C2 | an OTO child on its parent's first partial fill | agree on the fills: a capped parent's rest ends in the bar of its first fill; then the capped rest below | closed on bars | `c2_an_oto_child_fills_on_the_bar_of_its_parents_first_partial_on_both_engines` |
//! | C3 | an OCO sibling on the first partial fill | fill_timestamp #2: the simulator's none, the core's at bar 3 | open | `c3_an_oco_sibling_is_cancelled_on_the_first_partial_on_the_simulator_alone` |
//! | D4 | buy at the ask, sell at the bid | agree: stored bars carry no sides | deliberate (decision 0285, item 6) | `crates/vike-backtest/tests/events_core.rs`'s `both_says_the_engines_agree_in_one_line` |
//! | D12 | a reversal below the minimum | agree under `[risk] order_value_min`: both refuse it whole, by one id | closed for the risk floor | `d12_a_reversal_below_the_minimum`; the venue grid's split at the fill: the key `exchange.snap_to_properties` |
//! | E3 | an option's commission on its underlying | | refused | `CoreUnbuilt::OptionCommission` |
//! | F2 | the impact window, the coin's volume | agree, each fill priced by the impact | closed on bars | `f2_the_impact_window_on_bars_is_one_on_both_engines`; the quote clock: the ticks door (`crate::run::profile::events`'s `refuse_unbuilt_events`); the coin's volume: `CoreUnbuilt::CoinMargined` (`data.symbols`) |
//! | F3 | where the slippage setting comes from | agree | deliberate (the owner's ruling of 2026-11-18: the difference is live paper's) | `f3_a_backtests_slippage_is_its_strategys_on_both_engines` |
//! | H2 | when funding is charged | | refused on this base | the key `run.attach_funding` |
//! | I2 | the gate's context | agree: both refuse the market buy, by one id | closed for a resting order in the gate | `i2_a_resting_order_counts_in_the_gate_on_both_engines` |
//! | I9 | the liquidation decision's inputs | | refused | the keys `risk.maint_margin`, `risk.venue_style_liquidation` |
//! | I10 | executing the liquidation | | refused on this base | the key `risk.margin_call` |
//! | K2 | the FX rate | agree where the core books a conversion | closed there | `crates/vike-backtest/tests/events_core/conversion.rs`'s `a_yen_cross_books_on_the_core_as_on_the_simulator_across_its_pairs_weekends`, `a_usdt_symbol_books_one_to_one_where_its_pair_has_no_rate_on_the_core_as_on_the_simulator`; pairs of two intervals: `CoreUnbuilt::Conversion` (`account.conversion`) |
//! | K5 | a spot buy never spends more than the cash | | refused | `CoreUnbuilt::SpotLaw` (`account.margin_mode`) |
//! | N1 | cancel all | fill_timestamp #0 (ETHUSDT): the simulator's at bar 2, the core's none | open | `n1_cancel_all_pulls_one_symbol_on_the_simulator_and_every_symbol_on_the_core` |
//! | O1 | the bar step's order | its parts' rows: A4, B2, residual E1, I10 | no test of its own | |
//! | P1 | warm-up (`data.warmup`, a floor on the strategy's own) | agree: neither steps a mount before the floor's bar | closed | `crates/vike-backtest/tests/events_core/warmup.rs`'s `a_warmup_floor_holds_every_mount_until_its_bar_on_both_engines` |
//! | the soft leverage limit | the mount's leverage budget, the clamp | | refused | the keys `risk.mount_leverage_max`, `mounts.max_leverage`, `run.clamp_to_leverage` |
//! | pilot C1 | an exit 4 ulp off on the simulator | on the CI box's history (the pilot's re-run of 2026-12-28: simple_rsi, hyperliquid BTCUSDC.P, 1h, 2026): fill_size #115, the simulator's 0.021133656174337836, the core's 0.02113365617433785 | open, declared: the core is right (its exit is its entry's size exactly, the simulator's carries 4 ulp of float dust) | that run; no small case reproduces it: `pilot_c1_five_exits_of_five_entries`'s five exits agree |
//! | residual E1 | a fill hook's order meets the book from the next bar | fill_timestamp #1: the simulator's at bar 1, the core's none | open | `e1_a_fill_hooks_exit_fills_inside_the_entrys_bar_on_the_simulator_alone` |
//! | residual E3 | the detail bar's stamp | | does not arise (the simulator stamps the detail bar too) | |
//! | residual E4 | simultaneous mounts have no cash allocator | differ | open | `crates/vike-backtest/tests/events_core/simultaneous.rs`'s `simultaneous_on_both_names_the_cash_allocator` |
//! | residual E5 | an exit's facts are not journaled | | a live restart's, no backtest reaches it | |
//! | residual E6 | `price_order` cuts by levels when a bar arrives | | not pinned | |
//! | the capped rest | a volume-capped order's cut-off rest: the simulator's drop (`order.backtest.volume_cap`), the core's cancel | denials #0: the simulator's 1, the core's 0 | open, declared: the core is right (an accepted order, partly filled, whose rest the cap cuts ENDS as a cancel with its cause, `vike_model::CancelCause::VolumeCap`, `vike_fills::fill_resolution::volume_cap_rest`'s `Ends`; a denial is an order never accepted) | `capped_rest_a_volume_capped_rest_is_a_drop_on_the_simulator_and_a_cancel_on_the_core` |
//! | the market-to-limit leg | a market-to-limit leg of a list | fill_timestamp #0: the simulator's none (it drops the leg), the core's at bar 1 | open, declared: the core is right (it fills the leg by the market-to-limit law: at the open, `vike_model::order_fill_price`, and the rest the cap cut rests as a limit at that fill's price, `vike_fills::fill_resolution::volume_cap_rest`'s `Rests`) | `mtl_leg_a_market_to_limit_list_leg_is_dropped_by_the_simulator_and_filled_on_the_core` |
//!
//! The rows "OTO on the first partial fill", "`emulator_release_stops = false`" and "a reversal below the minimum" of
//! the four B14 adds are C2, A4 and D12. The paper laws' residuals E1 to E6 are the paper-laws port's; their ids are
//! not the 3b rows' (the 3b E3 is the option commission).

use vike_analytics::record::DataWarning;
use vike_analytics::{TradingRecord, TradingRecordSimulator, TradingRecordSource};
use vike_errors::ErrorId;
use vike_math::summation::exact_sum;
use vike_model::{Fill, OrderDrop};
use vike_trade_ledger::TradeClosedEntry;

use super::CoreRun;
use crate::HarnessError;
use crate::run::data_notes::{
    EventsCompared, EventsUnread, NoteBacktestEvents, NoteBacktestEventsCounts,
    NoteBacktestEventsPlace, NoteBacktestEventsUncompared, NoteBacktestEventsValue,
};
use crate::run::refusals::RefusalBacktestProfile;

/// What [`compare`] found: each side's counts (the simulator's, the core's), how many curve points differ, and the
/// first difference.
pub(crate) struct EventsParity {
    fills: (usize, usize),
    /// `None`: neither record holds a closed-trade block.
    closed: Option<(usize, usize)>,
    points: (usize, usize),
    curve_points_differing: usize,
    first: Option<EventsDifference>,
}

/// The first value the two engines differ on: what it is, the `at`-th of its kind, where, and each engine's value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EventsDifference {
    what: EventsCompared,
    at: usize,
    place: NoteBacktestEventsPlace,
    simulator: NoteBacktestEventsValue,
    core: NoteBacktestEventsValue,
}

/// Where a compared value is, borrowed from its record ([`NoteBacktestEventsPlace`] once it is the first difference).
#[derive(Clone, Copy)]
enum Place<'a> {
    Entry(&'a str, i64),
    Point(i64),
    Symbol(&'a str),
    Run,
}

/// A compared value, borrowed likewise ([`NoteBacktestEventsValue`] once it is the first difference).
#[derive(Clone, Copy, PartialEq)]
enum Value<'a> {
    Number(f64),
    Word(&'a str),
    Mode(vike_model::FillMode),
    Refusal(ErrorId),
    Lacking,
}

/// The simulator's run (its record `simulator`, the fills its engine booked `sim_fills`) against the core's (its
/// record `core`, its books' fills `core_fills`, how many orders it denied or its books rejected `core_dropped`, and,
/// past either of its caps, the time at or before which a simulator's drop it holds no equal of may be one it cut,
/// `cut_until`), in the module doc's order.
pub(crate) fn compare(
    simulator: &TradingRecord,
    sim_fills: Option<&[Fill]>,
    core: &TradingRecord,
    core_fills: &[Fill],
    core_dropped: u64,
    cut_until: Option<i64>,
) -> Result<EventsParity, HarnessError> {
    use EventsCompared::{
        CommissionsPaid, CurveLength, Denials, FinalEquity, FundingPaid, RoundTrips,
        StrategyFailures, SymbolRoundTripsPnl, SymbolSlotPnl,
    };
    let unread = |what| HarnessError::from(RefusalBacktestProfile::RunEventsBothUnread { what });
    let sim_fills = sim_fills.ok_or_else(|| unread(EventsUnread::FillMirror))?;
    let (TradingRecordSource::Backtest(sim_counts), TradingRecordSource::Backtest(core_counts)) =
        (&simulator.source, &core.source)
    else {
        return Err(unread(EventsUnread::BacktestCounters));
    };
    let (sim_curve, core_curve) = (
        curve_of(simulator).ok_or_else(|| unread(EventsUnread::EquityPointTimes))?,
        curve_of(core).ok_or_else(|| unread(EventsUnread::EquityPointTimes))?,
    );
    let (sim_drops, core_drops) = (
        drops_of(sim_counts).ok_or_else(|| unread(EventsUnread::DroppedOrderTimes))?,
        drops_of(core_counts).ok_or_else(|| unread(EventsUnread::DroppedOrderTimes))?,
    );
    let (sim_closed, core_closed) = (closed_rows(simulator), closed_rows(core));
    let blocks = simulator.closed_trades.is_some() || core.closed_trades.is_some();
    let differing = (0..sim_curve.len().max(core_curve.len()))
        .filter(|&at| match (sim_curve.get(at), core_curve.get(at)) {
            (Some(&(a_ts, a)), Some(&(b_ts, b))) => a_ts != b_ts || !same_figure(a, b),
            _ => true,
        })
        .count();
    let mut parity = EventsParity {
        fills: (sim_fills.len(), core_fills.len()),
        closed: blocks.then_some((sim_closed.len(), core_closed.len())),
        points: (sim_curve.len(), core_curve.len()),
        curve_points_differing: differing,
        first: None,
    };
    parity.walk(&in_time_order(sim_fills), &in_time_order(core_fills), fill_terms);
    parity.walk(&sim_closed, &core_closed, closed_terms);
    parity.check(CurveLength, 0, Place::Run, count(sim_curve.len()), count(core_curve.len()));
    parity.walk(&sim_curve, &core_curve, point_terms);
    for (what, a, b) in [
        (FinalEquity, simulator.final_equity, core.final_equity),
        (CommissionsPaid, simulator.commissions_paid, core.commissions_paid),
        (FundingPaid, simulator.funding_paid, core.funding_paid),
    ] {
        parity.check(what, 0, Place::Run, Value::Number(a), Value::Number(b));
    }
    parity.check(RoundTrips, 0, Place::Run, count(simulator.n_trades), count(core.n_trades));
    for (at, symbol) in symbols_of(simulator, core).into_iter().enumerate() {
        let (a, b) = (round_trips_pnl(simulator, symbol), round_trips_pnl(core, symbol));
        parity.check(SymbolRoundTripsPnl, at, Place::Symbol(symbol), a, b);
        let (a, b) = (slot_pnl(simulator, symbol), slot_pnl(core, symbol));
        parity.check(SymbolSlotPnl, at, Place::Symbol(symbol), a, b);
    }
    let (a, b) = (simulator.strategy_failures.count, core.strategy_failures.count);
    parity.check(StrategyFailures, 0, Place::Run, Value::Number(a as f64), Value::Number(b as f64));
    let a = sim_counts.dropped.len() as f64;
    parity.check(Denials, 0, Place::Run, Value::Number(a), Value::Number(core_dropped as f64));
    parity.walk_drops(&sim_drops, &core_drops, cut_until);
    Ok(parity)
}

/// `both`'s answer is `core_record` and one data warning more: [`compare`]'s first difference against the simulator's
/// run ([`NoteBacktestEvents::EnginesDiffer`]), else their agreement ([`NoteBacktestEvents::EnginesAgree`], beside
/// one log line).
pub(crate) fn note_parity(
    simulator: &TradingRecord,
    sim_fills: Option<&[Fill]>,
    core: &CoreRun,
    core_record: &mut TradingRecord,
) -> Result<(), HarnessError> {
    let dropped = super::record::denied_total(core)
        + core.rejections_total
        + core.dropped_at_end.len() as u64;
    let cut_until = super::record::drops_cut_until(core);
    let parity = compare(simulator, sim_fills, core_record, &core.fills, dropped, cut_until)?;
    let uncompared = cut_until.map_or(NoteBacktestEventsUncompared::Kinds, |until| {
        NoteBacktestEventsUncompared::KindsCut { until }
    });
    let counts = parity.counts();
    let note = match parity.first {
        Some(EventsDifference { what, at, place, simulator, core }) => {
            NoteBacktestEvents::EnginesDiffer {
                what,
                at,
                place,
                simulator,
                core,
                counts,
                uncompared,
            }
        }
        None => {
            let (fills, points) = (parity.fills.1, parity.points.1);
            let closed = parity.closed.map_or(0, |(_, core)| core);
            tracing::info!(fills, closed, points, "events engines agree");
            NoteBacktestEvents::EnginesAgree { counts, uncompared }
        }
    };
    core_record.data_warnings.push(DataWarning::of(&note));
    Ok(())
}

impl EventsParity {
    /// What each engine booked, the phrase of the note.
    fn counts(&self) -> NoteBacktestEventsCounts {
        let ((fills_simulator, fills_core), (points_simulator, points_core)) =
            (self.fills, self.points);
        let curve_points_differing = self.curve_points_differing;
        match self.closed {
            Some((closed_simulator, closed_core)) => NoteBacktestEventsCounts::Counted {
                fills_simulator,
                fills_core,
                closed_simulator,
                closed_core,
                points_simulator,
                points_core,
                curve_points_differing,
            },
            None => NoteBacktestEventsCounts::CountedNoBlock {
                fills_simulator,
                fills_core,
                points_simulator,
                points_core,
                curve_points_differing,
            },
        }
    }

    /// `what`, the `at`-th of its kind at `place`, kept as the first difference when none was kept before and the two
    /// differ.
    fn check(
        &mut self,
        what: EventsCompared,
        at: usize,
        place: Place<'_>,
        simulator: Value<'_>,
        core: Value<'_>,
    ) {
        if self.first.is_none() && !same(simulator, core) {
            let (simulator, core) = (simulator.note(), core.note());
            self.first = Some(EventsDifference { what, at, place: place.note(), simulator, core });
        }
    }

    /// Each entry of `simulator` against the one at its place in `core`, kind by kind (`terms`: where it is, then
    /// its values), to the first difference ([`Self::entry`]).
    fn walk<'a, T, const N: usize>(
        &mut self,
        simulator: &'a [T],
        core: &'a [T],
        terms: impl Fn(&'a T) -> (Place<'a>, [(EventsCompared, Value<'a>); N]),
    ) {
        for at in 0..simulator.len().max(core.len()) {
            if self.first.is_some() {
                return;
            }
            self.entry(at, simulator.get(at), core.get(at), &terms);
        }
    }

    /// The `at`-th entry of its kind, `simulator`'s against `core`'s, term by term (`terms`: where it is, then its
    /// values), each kept as the first difference where they differ; an entry one side lacks is [`Value::Lacking`]
    /// on that side.
    fn entry<'a, T, const N: usize>(
        &mut self,
        at: usize,
        simulator: Option<&'a T>,
        core: Option<&'a T>,
        terms: &impl Fn(&'a T) -> (Place<'a>, [(EventsCompared, Value<'a>); N]),
    ) {
        let lacking = |(place, terms): (Place<'a>, [(EventsCompared, Value<'a>); N])| {
            (place, terms.map(|(what, _)| (what, Value::Lacking)))
        };
        let ((place, a), (_, b)) = match (simulator.map(terms), core.map(terms)) {
            (Some(a), Some(b)) => (a, b),
            (Some(a), None) => (a, lacking(a)),
            (None, Some(b)) => (lacking(b), b),
            (None, None) => return,
        };
        for ((what, a), (_, b)) in a.into_iter().zip(b) {
            self.check(what, at, place, a, b);
        }
    }

    /// The dropped orders, each side's sorted by [`drop_key`] (the module doc's 7): every one the core kept against an
    /// equal one of the simulator's, every one of the simulator's against an equal one the core kept but one made at
    /// or before `until`, which the core may have cut. The first drop one side holds no equal of is the first
    /// difference, at the core's place: against the other side's lone drop at its time and symbol, else lacking there.
    fn walk_drops<'a>(
        &mut self,
        simulator: &'a [(i64, &'a OrderDrop)],
        core: &'a [(i64, &'a OrderDrop)],
        until: Option<i64>,
    ) {
        if self.first.is_some() {
            return;
        }
        let (sim_lone, core_lone) = lone_drops(simulator, core);
        let sim_lone = sim_lone.iter().map(|&i| &simulator[i]);
        let first_sim = sim_lone.clone().find(|a| until.is_none_or(|until| a.0 > until));
        let first_core = core_lone
            .first()
            .map(|&j| (j, &core[j]))
            .filter(|(_, b)| first_sim.is_none_or(|a| (b.0, &b.1.symbol) <= (a.0, &a.1.symbol)));
        let (at, a, b) = match (first_core, first_sim) {
            (Some((at, b)), _) => {
                let a = sim_lone.clone().find(|a| a.0 == b.0 && a.1.symbol == b.1.symbol);
                (at, a, Some(b))
            }
            (None, Some(a)) => (core.partition_point(|b| drop_key(b) < drop_key(a)), Some(a), None),
            (None, None) => return,
        };
        self.entry(at, a, b, &drop_terms);
    }
}

impl Place<'_> {
    fn note(self) -> NoteBacktestEventsPlace {
        match self {
            Place::Entry(symbol, timestamp) => {
                NoteBacktestEventsPlace::Entry { symbol: symbol.to_string(), timestamp }
            }
            Place::Point(timestamp) => NoteBacktestEventsPlace::Point { timestamp },
            Place::Symbol(symbol) => NoteBacktestEventsPlace::Symbol { symbol: symbol.to_string() },
            Place::Run => NoteBacktestEventsPlace::Run,
        }
    }
}

impl Value<'_> {
    fn note(self) -> NoteBacktestEventsValue {
        match self {
            Value::Number(value) => NoteBacktestEventsValue::Number { value },
            Value::Word(word) => NoteBacktestEventsValue::Word { word: word.to_string() },
            Value::Mode(mode) => NoteBacktestEventsValue::Word { word: format!("{mode:?}") },
            Value::Refusal(id) => NoteBacktestEventsValue::Refusal { number: id.0 },
            Value::Lacking => NoteBacktestEventsValue::Lacking,
        }
    }
}

/// The same value: a figure equal or of the same bits ([`same_figure`]), anything else equal.
fn same(a: Value<'_>, b: Value<'_>) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => same_figure(a, b),
        (a, b) => a == b,
    }
}

/// Equal, or the same bits.
fn same_figure(a: f64, b: f64) -> bool {
    a == b || a.to_bits() == b.to_bits()
}

/// A count as the figure it is compared as.
fn count(n: usize) -> Value<'static> {
    Value::Number(n as f64)
}

/// `fills` by time, then by symbol: the sort is stable, so one symbol's keep the order they were booked in.
fn in_time_order(fills: &[Fill]) -> Vec<&Fill> {
    let mut sorted: Vec<&Fill> = fills.iter().collect();
    sorted.sort_by_key(|fill| (fill.timestamp, fill.symbol));
    sorted
}

/// Where a fill is and what it is compared on, its time first.
fn fill_terms<'a>(fill: &'a &Fill) -> (Place<'a>, [(EventsCompared, Value<'a>); 8]) {
    use EventsCompared::{
        FillCommission, FillMaker, FillMode, FillPrice, FillSide, FillSize, FillSymbol,
        FillTimestamp,
    };
    let symbol = fill.symbol.as_str();
    let terms = [
        (FillTimestamp, Value::Number(fill.timestamp as f64)),
        (FillSymbol, Value::Word(symbol)),
        (FillSide, Value::Number(f64::from(fill.side))),
        (FillSize, Value::Number(fill.size)),
        (FillPrice, Value::Number(fill.price)),
        (FillCommission, Value::Number(fill.commission)),
        (FillMaker, Value::Number(f64::from(u8::from(fill.is_maker)))),
        (FillMode, Value::Mode(fill.mode)),
    ];
    (Place::Entry(symbol, fill.timestamp), terms)
}

/// The rows of `record`'s closed-trade block (none when the run reports no block), in a total order: symbol, entry
/// and exit time, side, quantity, the two prices, the net.
fn closed_rows(record: &TradingRecord) -> Vec<&TradeClosedEntry> {
    fn key(row: &TradeClosedEntry) -> (&str, i64, i64, i32) {
        (&row.symbol, row.entry_timestamp, row.exit_timestamp, row.side)
    }
    let mut rows: Vec<&TradeClosedEntry> =
        record.closed_trades.iter().flat_map(|block| &block.trades).collect();
    rows.sort_by(|a, b| {
        key(a)
            .cmp(&key(b))
            .then(a.qty.total_cmp(&b.qty))
            .then(a.entry_price.total_cmp(&b.entry_price))
            .then(a.exit_price.total_cmp(&b.exit_price))
            .then(a.net.total_cmp(&b.net))
    });
    rows
}

/// Where a closed row is (its symbol and entry) and what it is compared on, its entry time first.
fn closed_terms<'a>(row: &'a &TradeClosedEntry) -> (Place<'a>, [(EventsCompared, Value<'a>); 6]) {
    use EventsCompared::{
        ClosedEntryPrice, ClosedEntryTimestamp, ClosedExitPrice, ClosedExitTimestamp, ClosedNet,
        ClosedQty,
    };
    let terms = [
        (ClosedEntryTimestamp, Value::Number(row.entry_timestamp as f64)),
        (ClosedEntryPrice, Value::Number(row.entry_price)),
        (ClosedExitTimestamp, Value::Number(row.exit_timestamp as f64)),
        (ClosedExitPrice, Value::Number(row.exit_price)),
        (ClosedQty, Value::Number(f64::from(row.side) * row.qty)),
        (ClosedNet, Value::Number(row.net)),
    ];
    (Place::Entry(&row.symbol, row.entry_timestamp), terms)
}

/// `record`'s equity curve, each point beside its time; `None` when the two do not align.
fn curve_of(record: &TradingRecord) -> Option<Vec<(i64, f64)>> {
    let (stamps, points) = (&record.equity_timestamp, &record.equity_curve);
    (stamps.len() == points.len())
        .then(|| stamps.iter().copied().zip(points.iter().copied()).collect())
}

/// Where an equity point is and what it is compared on: its time, then its value.
fn point_terms(point: &(i64, f64)) -> (Place<'_>, [(EventsCompared, Value<'_>); 2]) {
    let (timestamp, equity) = *point;
    let terms = [
        (EventsCompared::CurveTimestamp, Value::Number(timestamp as f64)),
        (EventsCompared::CurvePoint, Value::Number(equity)),
    ];
    (Place::Point(timestamp), terms)
}

/// The symbols either record holds a round trip or a slot of, sorted.
fn symbols_of<'a>(simulator: &'a TradingRecord, core: &'a TradingRecord) -> Vec<&'a str> {
    let mut symbols: Vec<&str> = [simulator, core]
        .into_iter()
        .flat_map(|record| {
            let traded = record.trades.iter().map(|t| t.symbol.as_str());
            traded.chain(record.per_symbol_pnl.iter().map(|(slot, _)| slot.as_str()))
        })
        .collect();
    symbols.sort_unstable();
    symbols.dedup();
    symbols
}

/// `symbol`'s round trips in `record`, their P&L summed exactly.
fn round_trips_pnl(record: &TradingRecord, symbol: &str) -> Value<'static> {
    let pnl: Vec<f64> =
        record.trades.iter().filter(|t| t.symbol == symbol).map(|t| t.pnl).collect();
    Value::Number(exact_sum(&pnl))
}

/// `symbol`'s slot P&L in `record`, [`Value::Lacking`] where it carries none.
fn slot_pnl(record: &TradingRecord, symbol: &str) -> Value<'static> {
    let slot = record.per_symbol_pnl.iter().find(|(slot, _)| slot == symbol);
    slot.map_or(Value::Lacking, |(_, pnl)| Value::Number(*pnl))
}

/// `counts`' dropped orders, each beside its time, by [`drop_key`]; `None` when the two do not align.
fn drops_of(counts: &TradingRecordSimulator) -> Option<Vec<(i64, &OrderDrop)>> {
    if counts.dropped_at.len() != counts.dropped.len() {
        return None;
    }
    let mut drops: Vec<(i64, &OrderDrop)> =
        counts.dropped_at.iter().copied().zip(&counts.dropped).collect();
    drops.sort_by(|a, b| drop_key(a).cmp(&drop_key(b)));
    Some(drops)
}

/// A dropped order's total order, all it is compared on: its time, its symbol, its refusal (so drops of one instant
/// pair alike whatever order each engine listed them in).
fn drop_key<'a>(drop: &'a (i64, &OrderDrop)) -> (i64, &'a str, ErrorId) {
    (drop.0, drop.1.symbol.as_str(), drop.1.reason.id())
}

/// The indices of `simulator`'s drops and of `core`'s (each side's sorted by [`drop_key`]) the other side holds no
/// equal of: one merge of the two, each equal pair matched once.
fn lone_drops(
    simulator: &[(i64, &OrderDrop)],
    core: &[(i64, &OrderDrop)],
) -> (Vec<usize>, Vec<usize>) {
    let (mut i, mut j, mut lone) = (0, 0, (Vec::new(), Vec::new()));
    loop {
        match (simulator.get(i).map(drop_key), core.get(j).map(drop_key)) {
            (None, None) => return lone,
            (Some(a), Some(b)) if a == b => (i, j) = (i + 1, j + 1),
            (Some(a), b) if b.is_none_or(|b| a < b) => {
                lone.0.push(i);
                i += 1;
            }
            _ => {
                lone.1.push(j);
                j += 1;
            }
        }
    }
}

/// Where a dropped order is and what it is compared on: its time, its symbol, its refusal.
fn drop_terms<'a>(drop: &'a (i64, &OrderDrop)) -> (Place<'a>, [(EventsCompared, Value<'a>); 3]) {
    let (timestamp, order) = (drop.0, drop.1);
    let terms = [
        (EventsCompared::DropTimestamp, Value::Number(timestamp as f64)),
        (EventsCompared::DropSymbol, Value::Word(&order.symbol)),
        (EventsCompared::DropReason, Value::Refusal(order.reason.id())),
    ];
    (Place::Entry(&order.symbol, timestamp), terms)
}

#[cfg(test)]
#[path = "both_tests.rs"]
mod both_tests;
