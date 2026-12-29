//! Every data note renders back to the words its producer's `format!` wrote before it was typed, byte for byte, and
//! its code alone renders back to them through the screens' table (decision 0319): what a summary that carries the
//! id would show.

use std::collections::BTreeSet;

use super::*;

/// `note` is `words`, byte for byte, and its code alone renders back to them through the table.
fn pinned(note: &NoteBacktestData, words: &str) -> NoteBacktestDataId {
    assert_eq!(note.to_string(), words, "{note:?}");
    let code = vike_errors::ErrorEnum::checked_error(note)
        .unwrap_or_else(|| panic!("{note:?} does not render back to {words:?}"));
    assert_eq!(
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)).as_deref(),
        Some(words),
        "{note:?} through the table"
    );
    note.id()
}

fn s(text: &str) -> String {
    text.to_string()
}

/// Each variant against the old `format!`, at plain values and at a figure's edges (a negative, a non-finite ratio,
/// an extreme count, quotes inside a quoted name).
#[test]
fn every_data_note_renders_back_to_its_words() {
    let mut seen = BTreeSet::new();
    let mut pin = |note: NoteBacktestData, words: String| {
        seen.insert(pinned(&note, &words).word());
    };
    let e = "store error: no such file";
    pin(
        NoteBacktestData::SplitsUnread { error: s(e) },
        format!(
            "the operator's share splits could not be read ({e}), so this run reads every series \
             unadjusted"
        ),
    );
    for ratio in [4.0, 0.1, -0.0, f64::NAN, f64::INFINITY] {
        let (symbol, date) = ("AAPL.CFD", "2020-08-31");
        pin(
            NoteBacktestData::SplitAdjusted { symbol: s(symbol), date: s(date), ratio },
            format!("{} {} {} ×{}", crate::run::kept_rows::SPLIT_ADJUSTED, symbol, date, ratio),
        );
    }
    pin(
        NoteBacktestData::ListsUnread { error: s(e) },
        format!(
            "the datahub's instrument lists could not be read ({e}), so this run reads every \
             symbol's fiat quote and coin-margined face off its name and every input's market \
             class is unknown"
        ),
    );
    let missing = ["AAPL.CFD on dukascopy", "X on y"].join(", ");
    pin(
        NoteBacktestData::NoKeptRow { missing: missing.clone() },
        format!(
            "no kept instrument row for {missing} (the datahub's <project>/instruments/<venue>.json lists \
             none), so this run reads its fiat quote and whether it is coin-margined off its name (a \
             broker's name that states no currency is refused)"
        ),
    );
    pin(
        NoteBacktestData::CommissionNoKeptRow { missing: missing.clone() },
        format!(
            "no kept instrument row for {missing}, so the venue's commission table was not applied: these \
             fills paid no commission. `vike-trader data catalog refresh` writes the list; or state \
             [strategy.params] commission"
        ),
    );
    let options = "BTC-27MAR26-90000-C on deribit";
    pin(
        NoteBacktestData::CommissionOptionNotApplied { options: s(options) },
        format!(
            "{options}: an option, and the venue's commission table charges it on its underlying, which a \
             backtest does not apply yet, so the table was not applied: these fills paid no commission. \
             State [strategy.params] commission to charge one"
        ),
    );
    pin(
        NoteBacktestData::InventoryUnlisted { error: s(e) },
        format!(
            "this store cannot enumerate its inventory ({e}), so NO row count below is a \
             measurement — every series reads as not held because nobody could ask. An armed \
             data.require_coverage refuses on exactly this, rather than passing a run it \
             cannot prove"
        ),
    );
    let (lane, venue, series, kind) = ("user:me", "binance", "BTCUSDT", "bar");
    pin(
        NoteBacktestData::LaneUnreported {
            lane: s(lane),
            venue: s(venue),
            series: s(series),
            error: s(e),
        },
        format!(
            "the store could not report the lane source={lane} of {venue} {series} ({e}), so it \
             reads as not held"
        ),
    );
    pin(
        NoteBacktestData::GapsUnreported {
            kind: s(kind),
            venue: s(venue),
            series: s(series),
            error: s(e),
        },
        format!(
            "the store could not report gaps for {kind} {venue} {series} ({e}), so only the leading \
             and trailing ends of this series were checked — an interior hole would \
             not appear below"
        ),
    );
    pin(
        NoteBacktestData::PlanWalkforward,
        "[walkforward] slices this window into out-of-sample windows; the coverage below is \
         the WHOLE range every window is cut from, so a shortfall at either end lands in the \
         first or last window rather than being spread across all of them"
            .to_string(),
    );
    pin(
        NoteBacktestData::PlanParamscan,
        "[paramscan] runs this same slice once per grid point — the data facts below are the \
         same for every trial, so a coverage problem here is a problem with the whole search"
            .to_string(),
    );
    pin(
        NoteBacktestData::CoverageUnprovable,
        "coverage is UNPROVABLE: this store would not list what it holds, or the holes in a \
         series it holds, so the window was not fully checked"
            .to_string(),
    );
    for (absent, interval) in [(true, None), (true, Some("1m")), (false, None), (false, Some("1h"))]
    {
        let what = if absent { "holds no" } else { "does not cover the window for" };
        let words = format!(
            "the store {what} kind={} venue={} {}{}",
            kind,
            venue,
            series,
            interval.map(|i| format!(" interval={i}")).unwrap_or_default()
        );
        let (kind, venue, series) = (s(kind), s(venue), s(series));
        let note = match (absent, interval.map(s)) {
            (true, None) => NoteBacktestData::CoverageAbsent { kind, venue, series },
            (true, Some(interval)) => {
                NoteBacktestData::CoverageAbsentAt { kind, venue, series, interval }
            }
            (false, None) => NoteBacktestData::CoverageShort { kind, venue, series },
            (false, Some(interval)) => {
                NoteBacktestData::CoverageShortAt { kind, venue, series, interval }
            }
        };
        pin(note, words);
    }
    let (shortfall, window, length) = ("leading", "[2026-01-01, 2026-01-03)", "2d");
    pin(
        NoteBacktestData::CoverageSpan {
            shortfall: s(shortfall),
            window: s(window),
            length: s(length),
        },
        format!("    {shortfall} {window} ({length})"),
    );
    let cmd = "vike-trader data history fetch binance:BTCUSDT:1m --from 2026-01-01 --to 2026-01-03";
    pin(NoteBacktestData::CoverageFill { command: s(cmd) }, format!("    fill it with: {cmd}"));
    let why = "its bar tape stops before the window's end; x";
    pin(
        NoteBacktestData::UniverseAbsent { symbol: s(series), why: s(why) },
        format!("{series}: {why}"),
    );
    pin(
        NoteBacktestData::UniverseNoSeries { kind: s(kind), window: s(window) },
        format!("the store holds no {kind} series for it at all over {window}"),
    );
    pin(
        NoteBacktestData::UniverseLate { kind: s(kind), window: s(window), length: s(length) },
        format!(
            "its {kind} tape does not reach back to the window's start — {window} is missing ({length})"
        ),
    );
    pin(
        NoteBacktestData::UniverseEarly { kind: s(kind), window: s(window), length: s(length) },
        format!("its {kind} tape stops before the window's end — {window} is missing ({length})"),
    );
    for (absent, present) in [(1, 0), (3, 7), (usize::MAX - 1, 1)] {
        pin(
            NoteBacktestData::UniverseSurvivors { absent, declared: absent + present },
            format!(
                "{} of {} declared members were not there for the whole window — a symbol list \
                 chosen today is a list of SURVIVORS, and running it over a past window assumes \
                 every member existed then",
                absent,
                absent + present
            ),
        );
    }
    let symbol = "ETHUSDT";
    pin(
        NoteBacktestData::GridAbsent { symbol: s(symbol) },
        format!(
            "{symbol}: exchange.snap_to_properties is on and no grid a fill can round on is kept for \
             it (no kept instrument row, or one with no tick or no lot, or sizes counted in contracts \
             or dollars), so this report's fills skipped its tick and lot rounding, its min_qty and \
             min_notional, and any venue hold"
        ),
    );
    pin(
        NoteBacktestData::GridCurrentList { symbol: s(symbol) },
        format!(
            "{symbol}: exchange.snap_to_properties is on and this report's fills are rounded on the \
             grid its kept instrument row states NOW (the datahub's list, the one live trading \
             reads), not on the one the venue had over this window: a tick, lot or minimum the \
             venue changed inside the window was the new one for every fill"
        ),
    );
    pin(
        NoteBacktestData::GridLate { symbol: s(symbol) },
        format!(
            "{symbol}: exchange.snap_to_properties is on and the store's instrument properties for \
             it begin after this window opens, so this report's fills before the first record \
             skipped its tick and lot rounding, its min_qty and min_notional, and the run has no \
             venue hold, which it reads at its start"
        ),
    );
    let head = format!("input {:?} (read as {:?})", "vol \"x\"", "user:me:BTC:1h");
    for (edge, reads, late) in [
        ("first row opens after the window does", "no value until it closes", true),
        ("last row closes before the window ends", "that row to the end", false),
    ] {
        let words = format!(
            "{head}: the user's lane's {edge}, so the strategy reads {reads}: no row over {window} ({length})"
        );
        let (input, window, length) = (head.clone(), s(window), s(length));
        let note = if late {
            NoteBacktestData::LaneOpensLate { input, window, length }
        } else {
            NoteBacktestData::LaneClosesEarly { input, window, length }
        };
        pin(note, words);
    }
    pin(NoteBacktestData::UsdtRateNotFound, s("USDT→USD rate not found, booked 1:1"));
    let pair = "coinbase:USDT-USD:1d \"q\"";
    pin(
        NoteBacktestData::UsdtParAlways { pair: s(pair) },
        format!("USDT→USD rate {pair:?}: every moment of this run it has no rate was booked 1:1"),
    );
    for (days, listed) in [(1_i64, "2026-01-01"), (40, "2026-01-01 to 2026-02-09, 2026-03-01")] {
        pin(
            NoteBacktestData::UsdtParDays { pair: s(pair), days, listed: s(listed) },
            format!(
                "USDT→USD rate {pair:?}: no rate on {days} day(s) of this run, booked 1:1: {listed} (UTC)"
            ),
        );
    }
    let picked = "oanda:USDJPY:1h \"q\"";
    pin(
        NoteBacktestData::ConversionPicked { quote: s("JPY"), ledger: s("USD"), pair: s(picked) },
        format!(
            "JPY→USD rate {picked:?}: picked from the symbol's own venue, as account.conversion names no \
             pair for JPY (decision 0243, amended 2026-12-21)"
        ),
    );
    pin(
        NoteBacktestData::BarsFromLane { lane: s("user:mine") },
        format!(
            "bars read from the lane `{}` (data.source), not the venue's own candles",
            "user:mine"
        ),
    );
    let path = "/srv/data/my bars.csv";
    pin(
        NoteBacktestData::BarsFromFile { path: s(path) },
        format!(
            "bars read from the file {path} (data.file), not imported, not the venue's own candles"
        ),
    );
    pin(
        NoteBacktestData::NoFundingPerpetual { symbol: s(symbol), venue: s(venue) },
        format!(
            "{symbol}: a perpetual, and {} for it in this window, so this \
             report charged it NO FUNDING — fetch it with `vike-trader data history \
             fetch {venue}:{symbol}:funding`, or drop `run.attach_funding = true` to run \
             without it on purpose",
            crate::run::NO_FUNDING_HISTORY
        ),
    );
    pin(
        NoteBacktestData::NoFundingAttached { symbol: s(symbol) },
        format!(
            "{symbol}: run.attach_funding is on and {} for it in this \
             window, so this report charged it none",
            crate::run::NO_FUNDING_HISTORY
        ),
    );
    for (hours, at) in [(12.0, 1_767_225_600_000_i64), (0.04999, -1), (1e9, i64::MAX)] {
        pin(
            NoteBacktestData::FundingGaps { symbol: s(symbol), gaps: 3, widest: hours, after: at },
            format!(
                "{symbol}: the stored funding series has {} gap(s) wider than 1.5x the spacing around \
                 them (the widest {:.1}h, after {}); no funding is charged inside a gap — refetch \
                 `<venue>:{symbol}:funding` over it",
                3, hours, at,
            ),
        );
        pin(
            NoteBacktestData::FundingStartsLate { symbol: s(symbol), hours, first: at },
            format!(
                "{symbol}: the stored funding series starts {hours:.1}h after the run does (first point \
                 {at}); the run charges no funding before it"
            ),
        );
        pin(
            NoteBacktestData::FundingEndsEarly { symbol: s(symbol), hours, last: at },
            format!(
                "{symbol}: the stored funding series ends {hours:.1}h before the run does (last point \
                 {at}); the run charges no funding after it"
            ),
        );
    }
    let (leg, chain) = ("BTC-27JUN25-100000-C", "BTC \"weekly\"");
    pin(
        NoteBacktestData::OptionLegUnpriced { leg: s(leg), venue: s("deribit"), chain: s(chain) },
        format!(
            "{leg}: the {} chain {:?} holds no priced row of it in this window, so it did not \
             run and an order on it could never fill",
            "deribit", chain
        ),
    );
    for half in [0.05, 1.0, f64::NAN] {
        pin(
            NoteBacktestData::OptionAssumedSpread { venue: s("deribit"), chain: s(chain), half },
            format!(
                "the {} chain {:?} carries no bid or ask in this window (a chain derived from the venue's \
                 trades), so its legs trade at the mark less and plus an ASSUMED half-spread of {half} of the \
                 mark ([data.options] assumed_half_spread), not at a quote",
                "deribit", chain
            ),
        );
        pin(
            NoteBacktestData::OptionSpreadUnread { half, venue: s("deribit"), chain: s(chain) },
            format!(
                "[data.options] assumed_half_spread = {half} is not read: the {} chain {:?} carries the \
                 venue's bid and ask, which price its legs",
                "deribit", chain
            ),
        );
    }
    let legs = [leg, "ETH-1"].join(", ");
    pin(
        NoteBacktestData::OptionLegsInDollars { legs: legs.clone() },
        format!(
            "{legs}: the catalog values no unit of these legs (a coin-settled option's premium is coin \
             on the venue), so this run books each in dollars at the chain's mark, one unit of the \
             underlying a unit, and settles it in dollars at its intrinsic value"
        ),
    );
    pin(
        NoteBacktestData::TickSymbolSilent { symbol: s(symbol) },
        format!(
            "{symbol}: no quotes, trades or book events in this window, so it did not run and \
             this report does not include it"
        ),
    );
    let label = "reference binance:BTCUSDT";
    pin(
        NoteBacktestData::TickNothingHeard { label: s(label) },
        format!("{label}: nothing to hear in this window, so the strategy heard nothing from it"),
    );
    pin(
        NoteBacktestData::VectorNoClosedTrades,
        s(
            "a search's point or a combinatorial path's group on run.engine = \"vector\" builds no closed-trade \
           block (report.closed_trades_statistics): it runs on the bare kernel. Run it alone for its block",
        ),
    );
    let all: BTreeSet<_> = NoteBacktestDataId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(seen, all, "every variant is pinned");
}

/// Each line of a run on the core renders to its words, and its code alone renders back to them through the table.
#[test]
fn every_core_run_note_renders_back_to_its_words() {
    let mut seen = BTreeSet::new();
    let mut pin = |note: NoteBacktestEvents, words: &str| {
        assert_eq!(note.to_string(), words, "{note:?}");
        let code = vike_errors::ErrorEnum::checked_error(&note)
            .unwrap_or_else(|| panic!("{note:?} does not render back to {words:?}"));
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)).as_deref(),
            Some(words),
            "{note:?}"
        );
        seen.insert(note.id().word());
    };
    pin(
        NoteBacktestEvents::CoreDenialsTruncated { kept: 32, total: 40 },
        "the core denied 40 orders and keeps the newest 32, so of its denials the record's dropped orders list \
         those 32 alone",
    );
    pin(
        NoteBacktestEvents::CoreRejectionsTruncated { kept: 32, total: 40 },
        "the core's books rejected 40 orders and it keeps the newest 32, so of its rejections the record's \
         dropped orders list those 32 alone",
    );
    pin(
        NoteBacktestEvents::CoreNoExcursion { trades: 3, symbols: s("ETHUSDT, SOLUSDT") },
        "3 trades of ETHUSDT, SOLUSDT carry no excursion (mae and mfe 0): the run holds no bars of them",
    );
    pin(
        NoteBacktestEvents::CoreForecastsUnread,
        "the run on the core does not carry forecasts yet: a forecast the strategy published is not in its record",
    );
    let counts = NoteBacktestEventsCounts::Counted {
        fills_simulator: 12,
        fills_core: 11,
        closed_simulator: 6,
        closed_core: 5,
        points_simulator: 300,
        points_core: 299,
        curve_points_differing: 30,
    };
    let counted = "the simulator booked 12 fills, 6 closed trades and 300 equity points, the core 11, 5 and \
                   299, and 30 equity points differ";
    let no_block = NoteBacktestEventsCounts::CountedNoBlock {
        fills_simulator: 12,
        fills_core: 11,
        points_simulator: 300,
        points_core: 299,
        curve_points_differing: 0,
    };
    let unblocked = "the simulator booked 12 fills and 300 equity points, the core 11 and 299, and 0 equity \
                     points differ; neither record holds a closed-trade block (report.closed_trades_statistics is off), so \
                     no closed trade was compared";
    let mut phrases = BTreeSet::new();
    for (phrase, words) in [(&counts, counted), (&no_block, unblocked)] {
        renders_back(phrase, words);
        phrases.insert(phrase.id().word());
    }
    let all: BTreeSet<_> = NoteBacktestEventsCountsId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(phrases, all, "every counts phrase is pinned");
    let place =
        NoteBacktestEventsPlace::Entry { symbol: s("BTCUSDT"), timestamp: 1_577_840_400_000 };
    let mut places = BTreeSet::new();
    for (place, words) in [
        (place.clone(), "BTCUSDT at 1577840400000"),
        (NoteBacktestEventsPlace::Point { timestamp: 3_600_000 }, "the step at 3600000"),
        (NoteBacktestEventsPlace::Symbol { symbol: s("ETHUSDT") }, "ETHUSDT"),
        (NoteBacktestEventsPlace::Run, "the whole run"),
    ] {
        renders_back(&place, words);
        places.insert(place.id().word());
    }
    let all: BTreeSet<_> = NoteBacktestEventsPlaceId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(places, all, "every place is pinned");
    let number = |value| NoteBacktestEventsValue::Number { value };
    let mut values = BTreeSet::new();
    for (value, words) in [
        (number(1.0), "1"),
        (number(f64::NAN), "NaN"),
        (number(-0.25), "-0.25"),
        (NoteBacktestEventsValue::Word { word: s("NextOpen") }, "NextOpen"),
        (NoteBacktestEventsValue::Refusal { number: u64::MAX }, "refusal 18446744073709551615"),
        (NoteBacktestEventsValue::Lacking, "none (it has no such entry)"),
    ] {
        renders_back(&value, words);
        values.insert(value.id().word());
    }
    let all: BTreeSet<_> = NoteBacktestEventsValueId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(values, all, "every value is pinned");
    let uncompared = NoteBacktestEventsUncompared::Kinds;
    let not_compared = "Not compared: a fill's order ids, a round trip's own entry, exit, size, side, commissions and \
                        excursions (only each symbol's summed P&L and their count are), a closed trade's tag, net percent, run-up, \
                        drawdown, running net and bars, the closed-trade block's all, long and short \
                        statistics, how many rows it closed when it lists only its first, its open lots, account \
                        statistics and buy-and-hold line, a dropped order's figures (its refusal's params, its size and \
                        weight), the strategy's failure messages, time and whether it was disabled, its \
                        forecasts, the settle price, the simulator's counters (maker and taker fills, warm-up, \
                        deferrals, below-minimum reversals, intrabar hits, unpriced impact), the simulator's own \
                        data warnings, the equity log, the slots' P&L curves and a portfolio's mount rows";
    renders_back(&uncompared, not_compared);
    let cut = NoteBacktestEventsUncompared::KindsCut { until: 1_577_840_400_000 };
    let cut_words = not_compared.replace(
        "weight), the strategy's",
        "weight), the simulator's dropped orders made at or before 1577840400000, the later of the oldest denial \
         and the oldest rejection the core kept of each kind it cut, that match none it kept (the core may have \
         cut them: only their count is), the strategy's",
    );
    renders_back(&cut, &cut_words);
    assert_eq!(
        NoteBacktestEventsUncomparedId::ALL,
        [uncompared.id(), cut.id()],
        "its two variants are pinned"
    );
    for (simulator, core, values) in [
        (number(1.0), number(2.0), "the simulator's 1, the core's 2"),
        (
            NoteBacktestEventsValue::Lacking,
            number(1_577_840_400_000.0),
            "the simulator's none (it has no such entry), the core's 1577840400000",
        ),
    ] {
        let note = NoteBacktestEvents::EnginesDiffer {
            what: EventsCompared::FillSize,
            at: 0,
            place: place.clone(),
            simulator,
            core,
            counts: counts.clone(),
            uncompared: uncompared.clone(),
        };
        pin(
            note,
            &format!(
                "run.events = \"both\": the simulator and the core differ, first at fill_size #0 (BTCUSDT at \
                 1577840400000): {values}; {counted}. This record is the core's. {not_compared}"
            ),
        );
    }
    pin(
        NoteBacktestEvents::EnginesAgree { counts: no_block, uncompared },
        &format!(
            "run.events = \"both\": the simulator and the core agree on everything compared; {unblocked}. This \
             record is the core's. {not_compared}"
        ),
    );
    let all: BTreeSet<_> = NoteBacktestEventsId::ALL.iter().map(|id| id.word()).collect();
    assert_eq!(seen, all, "every variant is pinned");
}

/// `note` (a phrase of a core run's note) is `words`, byte for byte, and its code alone renders back to them through
/// the table.
fn renders_back<N: vike_errors::ErrorEnum + std::fmt::Debug>(note: &N, words: &str) {
    assert_eq!(note.to_string(), words, "{note:?}");
    let code = note.checked_error().unwrap_or_else(|| panic!("{note:?} does not render back"));
    assert_eq!(
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)).as_deref(),
        Some(words),
        "{note:?} through the table"
    );
}

/// The two readers that still decide on the words find their marks in the notes that spell them: a split's line is
/// said once (`crate::run::kept_rows::SPLIT_ADJUSTED`), and the report's funding term reads a series with no history
/// (`crate::run::NO_FUNDING_HISTORY`).
#[test]
fn the_marks_two_readers_decide_on_are_in_the_notes_that_spell_them() {
    let split =
        NoteBacktestData::SplitAdjusted { symbol: s("A"), date: s("2020-01-01"), ratio: 2.0 };
    assert!(split.to_string().starts_with(crate::run::kept_rows::SPLIT_ADJUSTED), "{split}");
    let symbol = s("ETHUSDT");
    for note in [
        NoteBacktestData::NoFundingPerpetual { symbol: symbol.clone(), venue: s("bybit") },
        NoteBacktestData::NoFundingAttached { symbol: symbol.clone() },
    ] {
        let words = note.to_string();
        assert!(words.starts_with(&format!("{symbol}: ")), "{words}");
        assert!(words.contains(crate::run::NO_FUNDING_HISTORY), "{words}");
    }
}
