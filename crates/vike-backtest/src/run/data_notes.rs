//! **What a run found wrong with its data and ran anyway, as DATA**: one [`NoteBacktestData`] variant per line of
//! `vike_analytics::TradingRecord::data_warnings`, each with its catalog id (decision 0319), built at the producer
//! that finds it: the kept instrument rows and the operator's splits (`crate::run::KeptRows`), the data plan, the
//! coverage gate and the universe rule (`crate::run::data_plan`), a user's lane, the USDT rate, a picked conversion
//! pair, where the bars came
//! from, the funding series, the option chain and the tick tape. A run on the live core adds its own lines
//! ([`NoteBacktestEvents`]): what its record holds less of than the run did, and under `run.events = "both"` the
//! first difference from the simulator's run ([`EventsCompared`] names what differs) or that the two agree, with what
//! was not compared.
//!
//! Each template is the line the producer wrote before it was typed, byte for byte (`data_notes_tests.rs` pins every
//! variant). The record keeps each line as a `vike_analytics::record::DataWarning` built at the producer
//! (`DataWarning::of`: the id beside the words), so the backtest plane sends the id (protocol 10) while `report.json`
//! keeps the words; a coverage or universe line also goes into a refusal's text and the `data.explain` document,
//! unchanged.
//!
//! ⚠ Two readers still decide on the words, so their marks stay beside the templates that spell them:
//! `crate::run::kept_rows::SPLIT_ADJUSTED` (a split's line is said once) and `crate::run::NO_FUNDING_HISTORY` (the
//! report's `funding_words`). The tests hold each template to its mark.
//!
//! An id is part of the published contract: keep it when the text is reworded, and add a variant rather than
//! repurpose one.

vike_errors::error_enum! {
    /// One data warning of a run, with its catalog id (the module doc).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteBacktestData with ids NoteBacktestDataId {
        /// The store could not serve the operator's share splits.
        SplitsUnread { error: String } => "backtest.data.splits_unread":
            "the operator's share splits could not be read ({error}), so this run reads every series unadjusted",
        /// A split of the series moved its bars before `date`.
        SplitAdjusted { symbol: String, date: String, ratio: f64 } => "backtest.data.split_adjusted":
            "split-adjusted: {symbol} {date} ×{ratio}",
        /// The store could not serve the datahub's kept instrument lists.
        ListsUnread { error: String } => "backtest.data.lists_unread":
            "the datahub's instrument lists could not be read ({error}), so this run reads every \
             symbol's fiat quote and coin-margined face off its name and every input's market \
             class is unknown",
        /// No kept row names these series (`<symbol> on <venue>`, joined by `, `).
        NoKeptRow { missing: String } => "backtest.data.no_kept_row":
            "no kept instrument row for {missing} (the datahub's <project>/instruments/<venue>.json lists \
             none), so this run reads its fiat quote and whether it is coin-margined off its name (a \
             broker's name that states no currency is refused)",
        /// No kept row names these series (`<symbol> on <venue>`, joined by `, `), each on a venue whose commission
        /// table charges, and the run states no commission: the table was not applied, so their fills paid none
        /// (`crate::run::KeptRows::commission_warnings`).
        CommissionNoKeptRow { missing: String } => "backtest.data.commission_no_kept_row":
            "no kept instrument row for {missing}, so the venue's commission table was not applied: these \
             fills paid no commission. `vike-trader data catalog refresh` writes the list; or state \
             [strategy.params] commission",
        /// These options (`<symbol> on <venue>`, joined by `, `: a series whose kept row the venue's table charges on its
        /// underlying, and each `[data.options]` leg) are charged by the venue's table on their underlying, which a
        /// backtest does not apply yet, and the run states no commission: their fills paid none.
        CommissionOptionNotApplied { options: String } => "backtest.data.commission_option_not_applied":
            "{options}: an option, and the venue's commission table charges it on its underlying, which a \
             backtest does not apply yet, so the table was not applied: these fills paid no commission. \
             State [strategy.params] commission to charge one",
        /// The store would not list its inventory.
        InventoryUnlisted { error: String } => "backtest.data.inventory_unlisted":
            "this store cannot enumerate its inventory ({error}), so NO row count below is a \
             measurement — every series reads as not held because nobody could ask. An armed \
             data.require_coverage refuses on exactly this, rather than passing a run it \
             cannot prove",
        /// The store could not report one lane's coverage.
        LaneUnreported { lane: String, venue: String, series: String, error: String }
            => "backtest.data.lane_unreported":
            "the store could not report the lane source={lane} of {venue} {series} ({error}), so it \
             reads as not held",
        /// The store could not report one series' gaps.
        GapsUnreported { kind: String, venue: String, series: String, error: String }
            => "backtest.data.gaps_unreported":
            "the store could not report gaps for {kind} {venue} {series} ({error}), so only the leading \
             and trailing ends of this series were checked — an interior hole would \
             not appear below",
        /// The plan of a walk-forward is its whole range.
        PlanWalkforward => "backtest.data.plan_walkforward":
            "[walkforward] slices this window into out-of-sample windows; the coverage below is \
             the WHOLE range every window is cut from, so a shortfall at either end lands in the \
             first or last window rather than being spread across all of them",
        /// The plan of a search is every trial's.
        PlanParamscan => "backtest.data.plan_paramscan":
            "[paramscan] runs this same slice once per grid point — the data facts below are the \
             same for every trial, so a coverage problem here is a problem with the whole search",
        /// The armed coverage gate could not prove the window.
        CoverageUnprovable => "backtest.data.coverage_unprovable":
            "coverage is UNPROVABLE: this store would not list what it holds, or the holes in a \
             series it holds, so the window was not fully checked",
        /// The store holds no such series (one with no interval).
        CoverageAbsent { kind: String, venue: String, series: String } => "backtest.data.coverage_absent":
            "the store holds no kind={kind} venue={venue} {series}",
        /// The store holds no such series at `interval`.
        CoverageAbsentAt { kind: String, venue: String, series: String, interval: String }
            => "backtest.data.coverage_absent_at":
            "the store holds no kind={kind} venue={venue} {series} interval={interval}",
        /// The store's series does not cover the window (one with no interval).
        CoverageShort { kind: String, venue: String, series: String } => "backtest.data.coverage_short":
            "the store does not cover the window for kind={kind} venue={venue} {series}",
        /// The store's series at `interval` does not cover the window.
        CoverageShortAt { kind: String, venue: String, series: String, interval: String }
            => "backtest.data.coverage_short_at":
            "the store does not cover the window for kind={kind} venue={venue} {series} interval={interval}",
        /// One missing span of a coverage finding, indented under it.
        CoverageSpan { shortfall: String, window: String, length: String } => "backtest.data.coverage_span":
            "    {shortfall} {window} ({length})",
        /// The command that would fill a coverage finding's first span, indented under it.
        CoverageFill { command: String } => "backtest.data.coverage_fill": "    fill it with: {command}",
        /// A declared member of the universe was not there for the whole window: `why` is its shortfalls
        /// ([`Self::UniverseNoSeries`], [`Self::UniverseLate`], [`Self::UniverseEarly`]) joined by `; `.
        UniverseAbsent { symbol: String, why: String } => "backtest.data.universe_absent": "{symbol}: {why}",
        /// A member's store holds none of its series over the window.
        UniverseNoSeries { kind: String, window: String } => "backtest.data.universe_no_series":
            "the store holds no {kind} series for it at all over {window}",
        /// A member's tape opens after the window does.
        UniverseLate { kind: String, window: String, length: String } => "backtest.data.universe_late":
            "its {kind} tape does not reach back to the window's start — {window} is missing ({length})",
        /// A member's tape ends before the window does.
        UniverseEarly { kind: String, window: String, length: String } => "backtest.data.universe_early":
            "its {kind} tape stops before the window's end — {window} is missing ({length})",
        /// How many declared members were not there: the survivorship line.
        UniverseSurvivors { absent: usize, declared: usize } => "backtest.data.universe_survivors":
            "{absent} of {declared} declared members were not there for the whole window — a symbol list \
             chosen today is a list of SURVIVORS, and running it over a past window assumes \
             every member existed then",
        /// `exchange.snap_to_properties` with no grid for the symbol: no kept row and no list to hold one (a user's
        /// lane, a data provider's series, a venue with no kept list), or a row that states none a base-sized fill
        /// can round on (`vike_catalog::trading_grid`).
        GridAbsent { symbol: String } => "backtest.data.grid_absent":
            "{symbol}: exchange.snap_to_properties is on and no grid a fill can round on is kept for \
             it (no kept instrument row, or one with no tick or no lot, or sizes counted in contracts \
             or dollars), so this report's fills skipped its tick and lot rounding, its min_qty and \
             min_notional, and any venue hold",
        /// `exchange.snap_to_properties`: the fills round on the kept row's grid of NOW (decision 0337).
        GridCurrentList { symbol: String } => "backtest.data.grid_current_list":
            "{symbol}: exchange.snap_to_properties is on and this report's fills are rounded on the \
             grid its kept instrument row states NOW (the datahub's list, the one live trading \
             reads), not on the one the venue had over this window: a tick, lot or minimum the \
             venue changed inside the window was the new one for every fill",
        /// `exchange.snap_to_properties` with instrument properties that begin after the window opens. No run says
        /// it since decision 0337 (a run's grid is its kept row's); an older backtesthub's id still words.
        GridLate { symbol: String } => "backtest.data.grid_late":
            "{symbol}: exchange.snap_to_properties is on and the store's instrument properties for \
             it begin after this window opens, so this report's fills before the first record \
             skipped its tick and lot rounding, its min_qty and min_notional, and the run has no \
             venue hold, which it reads at its start",
        /// A user's lane `input` (`input "<name>"`, with its spelling when it differs) opens after the window does.
        LaneOpensLate { input: String, window: String, length: String } => "backtest.data.lane_opens_late":
            "{input}: the user's lane's first row opens after the window does, so the strategy reads no value \
             until it closes: no row over {window} ({length})",
        /// A user's lane `input` closes before the window ends.
        LaneClosesEarly { input: String, window: String, length: String } => "backtest.data.lane_closes_early":
            "{input}: the user's lane's last row closes before the window ends, so the strategy reads that row \
             to the end: no row over {window} ({length})",
        /// The run looked for a USDT-USD series itself and the store holds none. Said by no run since decision
        /// 0243's amendment of 2026-12-27 (a USDT quote no row names is a dollar, nothing looked for); kept so a
        /// run saved by an older release still reads its words.
        UsdtRateNotFound => "backtest.data.usdt_rate_not_found": "USDT→USD rate not found, booked 1:1",
        /// The USDT pair of an unbounded run, booked one-to-one wherever it has no rate.
        UsdtParAlways { pair: String } => "backtest.data.usdt_par_always":
            "USDT→USD rate {pair:?}: every moment of this run it has no rate was booked 1:1",
        /// The USDT pair had no rate on `days` of the run's UTC days, `listed` (days and ranges, joined by `, `).
        UsdtParDays { pair: String, days: i64, listed: String } => "backtest.data.usdt_par_days":
            "USDT→USD rate {pair:?}: no rate on {days} day(s) of this run, booked 1:1: {listed} (UTC)",
        /// The run picked the pair of a foreign fiat quote on its symbol's own venue, no row naming one.
        ConversionPicked { quote: String, ledger: String, pair: String } => "backtest.data.conversion_picked":
            "{quote}→{ledger} rate {pair:?}: picked from the symbol's own venue, as account.conversion names no \
             pair for {quote} (decision 0243, amended 2026-12-21)",
        /// The bars came from a lane (`data.source`).
        BarsFromLane { lane: String } => "backtest.data.bars_from_lane":
            "bars read from the lane `{lane}` (data.source), not the venue's own candles",
        /// The bars came from a file (`data.file`).
        BarsFromFile { path: String } => "backtest.data.bars_from_file":
            "bars read from the file {path} (data.file), not imported, not the venue's own candles",
        /// A perpetual with no funding history in the window: charged no funding.
        NoFundingPerpetual { symbol: String, venue: String } => "backtest.data.no_funding_perpetual":
            "{symbol}: a perpetual, and the store holds no funding history for it in this window, so this \
             report charged it NO FUNDING — fetch it with `vike-trader data history \
             fetch {venue}:{symbol}:funding`, or drop `run.attach_funding = true` to run \
             without it on purpose",
        /// `run.attach_funding` on a series with no funding history in the window.
        NoFundingAttached { symbol: String } => "backtest.data.no_funding_attached":
            "{symbol}: run.attach_funding is on and the store holds no funding history for it in this \
             window, so this report charged it none",
        /// The funding series has `gaps` interior holes, the widest `widest` hours after the point `after`.
        FundingGaps { symbol: String, gaps: usize, widest: f64, after: i64 } => "backtest.data.funding_gaps":
            "{symbol}: the stored funding series has {gaps} gap(s) wider than 1.5x the spacing around \
             them (the widest {widest:.1}h, after {after}); no funding is charged inside a gap — refetch \
             `<venue>:{symbol}:funding` over it",
        /// The funding series starts `hours` after the run does.
        FundingStartsLate { symbol: String, hours: f64, first: i64 } => "backtest.data.funding_starts_late":
            "{symbol}: the stored funding series starts {hours:.1}h after the run does (first point \
             {first}); the run charges no funding before it",
        /// The funding series ends `hours` before the run does.
        FundingEndsEarly { symbol: String, hours: f64, last: i64 } => "backtest.data.funding_ends_early":
            "{symbol}: the stored funding series ends {hours:.1}h before the run does (last point \
             {last}); the run charges no funding after it",
        /// An option leg with no priced row in the window.
        OptionLegUnpriced { leg: String, venue: String, chain: String } => "backtest.data.option_leg_unpriced":
            "{leg}: the {venue} chain {chain:?} holds no priced row of it in this window, so it did not \
             run and an order on it could never fill",
        /// An unquoted chain's legs trade at the mark and the ASSUMED half-spread.
        OptionAssumedSpread { venue: String, chain: String, half: f64 } => "backtest.data.option_assumed_spread":
            "the {venue} chain {chain:?} carries no bid or ask in this window (a chain derived from the venue's \
             trades), so its legs trade at the mark less and plus an ASSUMED half-spread of {half} of the \
             mark ([data.options] assumed_half_spread), not at a quote",
        /// A quoted chain leaves the assumed half-spread unread.
        OptionSpreadUnread { half: f64, venue: String, chain: String } => "backtest.data.option_spread_unread":
            "[data.options] assumed_half_spread = {half} is not read: the {venue} chain {chain:?} carries the \
             venue's bid and ask, which price its legs",
        /// Legs the catalog values no unit of (joined by `, `), booked in dollars.
        OptionLegsInDollars { legs: String } => "backtest.data.option_legs_in_dollars":
            "{legs}: the catalog values no unit of these legs (a coin-settled option's premium is coin \
             on the venue), so this run books each in dollars at the chain's mark, one unit of the \
             underlying a unit, and settles it in dollars at its intrinsic value",
        /// A tick series with no event in its window: it did not run.
        TickSymbolSilent { symbol: String } => "backtest.data.tick_symbol_silent":
            "{symbol}: no quotes, trades or book events in this window, so it did not run and \
             this report does not include it",
        /// A feed the strategy hears beside its market held nothing in the window.
        TickNothingHeard { label: String } => "backtest.data.tick_nothing_heard":
            "{label}: nothing to hear in this window, so the strategy heard nothing from it",
        /// A search's point or a combinatorial path's group on the vectorized kernel (`run.engine = "vector"`,
        /// `crate::run::vector_route`) runs on the bare kernel, which keeps no fill a closed-trade block is folded
        /// from: its record holds no such block.
        VectorNoClosedTrades => "backtest.data.vector_no_closed_trades":
            "a search's point or a combinatorial path's group on run.engine = \"vector\" builds no closed-trade \
             block (report.closed_trades_statistics): it runs on the bare kernel. Run it alone for its block",
    }
}

vike_errors::error_enum! {
    /// One line a run on the live core (`run.events = "core"` or `"both"`, `crate::run::core_route`) adds to the
    /// record's data warnings: what its record holds less of than the run did, and under `both` the first place the
    /// simulator's run of the same profile differs, or that it agrees.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteBacktestEvents with ids NoteBacktestEventsId {
        /// The core keeps its newest `kept` denials; the run denied `total` (its rejections are cut apart, said by
        /// [`Self::CoreRejectionsTruncated`]).
        CoreDenialsTruncated { kept: usize, total: u64 } => "backtest.events.core_denials_truncated":
            "the core denied {total} orders and keeps the newest {kept}, so of its denials the record's dropped \
             orders list those {kept} alone",
        /// The core keeps its newest `kept` rejections, as many as the denials it keeps; its books rejected `total`.
        CoreRejectionsTruncated { kept: usize, total: u64 } => "backtest.events.core_rejections_truncated":
            "the core's books rejected {total} orders and it keeps the newest {kept}, so of its rejections the \
             record's dropped orders list those {kept} alone",
        /// Trades of symbols the run holds no bars of carry no excursion.
        CoreNoExcursion { trades: usize, symbols: String } => "backtest.events.core_no_excursion":
            "{trades} trades of {symbols} carry no excursion (mae and mfe 0): the run holds no bars of them",
        /// The core route does not carry a strategy's forecasts yet.
        CoreForecastsUnread => "backtest.events.core_forecasts_unread":
            "the run on the core does not carry forecasts yet: a forecast the strategy published is not in its \
             record",
        /// `run.events = "both"`: the first `what` the two engines differ on, the `at`-th of its kind, found at
        /// `place`, with each engine's value, what each booked and what was not compared. The record is the core's.
        EnginesDiffer {
            what: EventsCompared,
            at: usize,
            place: NoteBacktestEventsPlace,
            simulator: NoteBacktestEventsValue,
            core: NoteBacktestEventsValue,
            counts: NoteBacktestEventsCounts,
            uncompared: NoteBacktestEventsUncompared,
        } => "backtest.events.engines_differ":
            "run.events = \"both\": the simulator and the core differ, first at {what} #{at} ({place}): the \
             simulator's {simulator}, the core's {core}; {counts}. This record is the core's. {uncompared}",
        /// `run.events = "both"`: the two engines agree on everything compared, what each booked and what was not
        /// compared. The record is the core's.
        EnginesAgree { counts: NoteBacktestEventsCounts, uncompared: NoteBacktestEventsUncompared }
            => "backtest.events.engines_agree":
            "run.events = \"both\": the simulator and the core agree on everything compared; {counts}. This \
             record is the core's. {uncompared}",
    }
}

vike_errors::error_enum! {
    /// What each engine of `run.events = "both"` booked: one phrase of [`NoteBacktestEvents::EnginesDiffer`] and
    /// [`NoteBacktestEvents::EnginesAgree`], whose sentences hold more holes than an error code carries params
    /// (`vike_errors::MAX_PARAMS`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteBacktestEventsCounts with ids NoteBacktestEventsCountsId {
        /// Each engine's fills, closed trades and equity points, and how many points of the two curves differ (one
        /// curve's points past the other's end among them).
        Counted {
            fills_simulator: usize,
            fills_core: usize,
            closed_simulator: usize,
            closed_core: usize,
            points_simulator: usize,
            points_core: usize,
            curve_points_differing: usize,
        } => "backtest.events.counted":
            "the simulator booked {fills_simulator} fills, {closed_simulator} closed trades and \
             {points_simulator} equity points, the core {fills_core}, {closed_core} and {points_core}, and \
             {curve_points_differing} equity points differ",
        /// [`Self::Counted`] of a run whose records hold no closed-trade block (`report.closed_trades_statistics` off).
        CountedNoBlock {
            fills_simulator: usize,
            fills_core: usize,
            points_simulator: usize,
            points_core: usize,
            curve_points_differing: usize,
        } => "backtest.events.counted_no_block":
            "the simulator booked {fills_simulator} fills and {points_simulator} equity points, the core \
             {fills_core} and {points_core}, and {curve_points_differing} equity points differ; neither record \
             holds a closed-trade block (report.closed_trades_statistics is off), so no closed trade was compared",
    }
}

vike_errors::error_enum! {
    /// Where the first difference of [`NoteBacktestEvents::EnginesDiffer`] is: the entry's symbol and time, an
    /// equity point's step, a symbol, or the whole run.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteBacktestEventsPlace with ids NoteBacktestEventsPlaceId {
        /// A fill, a closed trade or a dropped order: its symbol and its time (a closed trade's entry), epoch ms.
        Entry { symbol: String, timestamp: i64 } => "backtest.events.place_entry": "{symbol} at {timestamp}",
        /// An equity point: its step's time, epoch ms.
        Point { timestamp: i64 } => "backtest.events.place_point": "the step at {timestamp}",
        /// One symbol's figure.
        Symbol { symbol: String } => "backtest.events.place_symbol": "{symbol}",
        /// A figure of the whole run.
        Run => "backtest.events.place_run": "the whole run",
    }
}

vike_errors::error_enum! {
    /// One engine's value in [`NoteBacktestEvents::EnginesDiffer`].
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteBacktestEventsValue with ids NoteBacktestEventsValueId {
        /// A figure.
        Number { value: f64 } => "backtest.events.value_number": "{value}",
        /// A word: a fill's symbol or its mode.
        Word { word: String } => "backtest.events.value_word": "{word}",
        /// A dropped order's reason: its refusal's catalog number (`refusals.json`'s `number`).
        Refusal { number: u64 } => "backtest.events.value_refusal": "refusal {number}",
        /// The engine has no such entry.
        Lacking => "backtest.events.value_lacking": "none (it has no such entry)",
    }
}

vike_errors::error_enum! {
    /// What `run.events = "both"` does not compare: one phrase of [`NoteBacktestEvents::EnginesDiffer`] and
    /// [`NoteBacktestEvents::EnginesAgree`], said by both.
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteBacktestEventsUncompared with ids NoteBacktestEventsUncomparedId {
        /// Every kind both records carry that is not compared (`crate::run::core_route::both`'s module doc), of a run
        /// whose core kept every drop.
        Kinds => "backtest.events.uncompared":
            "Not compared: a fill's order ids, a round trip's own entry, exit, size, side, commissions and excursions \
             (only each symbol's summed P&L and their count are), a closed trade's tag, net percent, run-up, drawdown, running net \
             and bars, the closed-trade block's all, long and short statistics, how many rows it closed when it \
             lists only its first, its open lots, account statistics and buy-and-hold line, a dropped \
             order's figures (its refusal's params, its size and weight), the strategy's failure messages, time \
             and whether it was disabled, its forecasts, the settle price, the simulator's counters (maker and \
             taker fills, warm-up, deferrals, below-minimum reversals, intrabar hits, unpriced impact), the \
             simulator's own data warnings, the equity log, the slots' P&L curves and a portfolio's mount rows",
        /// [`Self::Kinds`] of a run whose core cut its denials or its rejections (it keeps the newest of each): the
        /// simulator's drops made at or before `until` (epoch ms, `crate::run::core_route::record`'s
        /// `drops_cut_until`) that match none the core kept, which it may have cut, are counted alone.
        KindsCut { until: i64 } => "backtest.events.uncompared_cut":
            "Not compared: a fill's order ids, a round trip's own entry, exit, size, side, commissions and excursions \
             (only each symbol's summed P&L and their count are), a closed trade's tag, net percent, run-up, drawdown, running net \
             and bars, the closed-trade block's all, long and short statistics, how many rows it closed when it \
             lists only its first, its open lots, account statistics and buy-and-hold line, a dropped \
             order's figures (its refusal's params, its size and weight), the simulator's dropped orders made at \
             or before {until}, the later of the oldest denial and the oldest rejection the core kept of each kind \
             it cut, that match none it kept (the core may have cut them: only their count is), the strategy's \
             failure messages, time and whether it was disabled, its forecasts, the settle price, the simulator's \
             counters (maker and taker fills, warm-up, deferrals, below-minimum reversals, intrabar hits, unpriced \
             impact), the simulator's own data warnings, the equity log, the slots' P&L curves and a portfolio's \
             mount rows",
    }
}

vike_utility::word_enum! {
    /// WHAT `run.events = "both"` compares between its two engines (`crate::run::core_route`'s `both`), in the order
    /// it compares them: the first that differs is named by [`NoteBacktestEvents::EnginesDiffer`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EventsCompared {
        /// A fill's time, epoch ms.
        FillTimestamp => "fill_timestamp",
        /// A fill's symbol.
        FillSymbol => "fill_symbol",
        /// A fill's side: 1 a buy, -1 a sell.
        FillSide => "fill_side",
        /// A fill's size.
        FillSize => "fill_size",
        /// A fill's price.
        FillPrice => "fill_price",
        /// A fill's commission.
        FillCommission => "fill_commission",
        /// Whether a fill was a maker's: 1 or 0.
        FillMaker => "fill_maker",
        /// How a fill was made (`vike_model::FillMode`).
        FillMode => "fill_mode",
        /// A closed trade's entry time, epoch ms.
        ClosedEntryTimestamp => "closed_entry_timestamp",
        /// A closed trade's entry price.
        ClosedEntryPrice => "closed_entry_price",
        /// A closed trade's exit time, epoch ms.
        ClosedExitTimestamp => "closed_exit_timestamp",
        /// A closed trade's exit price.
        ClosedExitPrice => "closed_exit_price",
        /// A closed trade's quantity, signed by its side.
        ClosedQty => "closed_qty",
        /// A closed trade's net.
        ClosedNet => "closed_net",
        /// How many points the equity curve holds.
        CurveLength => "curve_length",
        /// One point's time, epoch ms.
        CurveTimestamp => "curve_timestamp",
        /// One point of the equity curve.
        CurvePoint => "curve_point",
        /// The run's final equity.
        FinalEquity => "final_equity",
        /// The commission the run paid.
        CommissionsPaid => "commissions_paid",
        /// The funding the run paid (received-positive).
        FundingPaid => "funding_paid",
        /// How many round trips the record holds.
        RoundTrips => "round_trips",
        /// One symbol's round trips' P&L, summed exactly.
        SymbolRoundTripsPnl => "symbol_round_trips_pnl",
        /// One slot's P&L, before commission.
        SymbolSlotPnl => "symbol_slot_pnl",
        /// How many of the strategy's hook calls failed.
        StrategyFailures => "strategy_failures",
        /// How many orders the engine dropped: denied, or rejected by its books.
        Denials => "denials",
        /// When a dropped order was refused, epoch ms.
        DropTimestamp => "drop_timestamp",
        /// A dropped order's symbol.
        DropSymbol => "drop_symbol",
        /// Why a dropped order was refused: its refusal.
        DropReason => "drop_reason",
    }
}

impl std::fmt::Display for EventsCompared {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.word())
    }
}

vike_utility::word_enum! {
    /// WHAT a record of `run.events = "both"`'s two engines lacks, so they cannot be compared
    /// (`crate::run::refusals::RefusalBacktestProfile::RunEventsBothUnread`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EventsUnread {
        /// The simulator's run kept no fill mirror.
        FillMirror => "fill_mirror",
        /// The record's source is not a backtest's, so it holds no backtest counters.
        BacktestCounters => "backtest_counters",
        /// The curve's stamps do not align with its points.
        EquityPointTimes => "equity_point_times",
        /// The dropped orders' times do not align with the dropped orders.
        DroppedOrderTimes => "dropped_order_times",
    }
}

impl std::fmt::Display for EventsUnread {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.word())
    }
}

#[cfg(test)]
#[path = "data_notes_tests.rs"]
mod data_notes_tests;
