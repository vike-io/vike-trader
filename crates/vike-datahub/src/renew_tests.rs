use std::sync::Mutex;

use vike_config::datahub_renew::DATAHUB_RENEW_DAYS;
use vike_marketdata::Bar;
use vike_model::SeriesOrigin;

use super::*;
use crate::backfill::{BackfillFn, BarsFromFinerFn};

fn iv(word: &str) -> BarInterval {
    BarInterval::from_word(word).expect("a test interval")
}

fn series(kind: StoreKindId, venue: Venue, symbol: &str, interval: Option<&str>) -> SeriesId {
    SeriesId::per_symbol(kind, SeriesOrigin::venue(venue), symbol, interval.map(iv))
}

fn bar(venue: Venue, symbol: &str, interval: &str) -> SeriesId {
    series(StoreKindId::Bar, venue, symbol, Some(interval))
}

/// What a test collector was asked: the symbol, the interval and the window.
type AskedWindow = (String, String, i64, i64);

/// What a test vendor row was asked: the market, the symbol, the interval and the window.
type VendorAsked = (Option<String>, String, String, i64, i64);

fn plan(list: &str) -> RenewPlan {
    RenewPlan::from_rows(Some(list), Some("02:40"), Some(3), Some(0)).unwrap().unwrap()
}

/// A run's `request_name` that asks every stored name as it is: the kept lists are the process's, so another test's
/// held rows must not decide what these runs ask.
fn stored_as_asked(_: Venue, stored: &str) -> Option<String> {
    Some(stored.to_string())
}

/// The two numbers `vike-config` restates because it cannot name them, held to their owners here.
#[test]
fn the_rows_restated_bounds_are_the_import_lanes() {
    assert_eq!(
        i64::from(*DATAHUB_RENEW_DAYS.end()),
        vike_datahub_client::archive::IMPORT_MAX_DAYS,
        "each import request of a run spans the run's whole window"
    );
    assert_eq!(DATAHUB_RENEW_IMPORT_FORMAT, vike_data::archive_day::DUKASCOPY_BI5_FORMAT);
}

#[test]
fn no_list_or_an_empty_one_renews_nothing_and_a_list_needs_a_time() {
    assert_eq!(RenewPlan::from_rows(None, Some("02:40"), None, None), Ok(None));
    assert_eq!(RenewPlan::from_rows(Some(""), None, None, None), Ok(None));
    let err = RenewPlan::from_rows(Some("fetch:binance:*:1h"), None, None, None).unwrap_err();
    assert!(err.contains("config.datahub_renew_at_utc"), "{err}");
    let plan = RenewPlan::from_rows(Some("fetch:binance:*:1h"), Some("02:40"), None, None)
        .unwrap()
        .unwrap();
    assert_eq!(plan.at_minute, 160);
    assert_eq!(plan.days, DEFAULT_DATAHUB_RENEW_DAYS);
    assert_eq!(plan.pause, Duration::from_millis(u64::from(DEFAULT_DATAHUB_RENEW_PAUSE_MS)));
}

#[test]
fn the_next_run_is_the_first_such_minute_after_now() {
    let day = 20_000 * MS_PER_DAY;
    let at = 160; // 02:40
    let run = day + 160 * 60_000;
    assert_eq!(next_run_after(day, at), run, "midnight: today's");
    assert_eq!(next_run_after(run - 1, at), run, "a millisecond before: today's");
    assert_eq!(next_run_after(run, at), run + MS_PER_DAY, "at the minute itself: tomorrow's");
    assert_eq!(next_run_after(day + MS_PER_DAY - 1, at), run + MS_PER_DAY);
}

/// An `import:` run asks only days the import takes: they end at the newest one past the margin, never at today (the CI box,
/// 2026-12-28: a window ending today under Dukascopy's two days asked only days refused `TooRecent`, every run).
#[test]
fn an_import_run_asks_the_newest_settled_days_never_today() {
    let day = 20_000 * MS_PER_DAY;
    let margin = 2 * MS_PER_DAY;
    let at_0240 = day + 160 * 60_000;
    assert_eq!(import_days(at_0240, margin, 3), (day - 5 * MS_PER_DAY, day - 3 * MS_PER_DAY));
    assert_eq!(
        import_days(at_0240, 0, 1),
        (day - MS_PER_DAY, day - MS_PER_DAY),
        "no margin: yesterday"
    );
    // the import's own rule (`settled_at`): the last day asked is settled, the day after it is not
    let settled = |d: i64, now: i64| d + MS_PER_DAY - 1 < now - margin;
    for now in [day, at_0240, day + MS_PER_DAY - 1, day + 7 * 3_600_000 + 13] {
        let (first, last) = import_days(now, margin, 3);
        assert!(settled(last, now) && !settled(last + MS_PER_DAY, now), "{now}");
        assert_eq!(last - first, 2 * MS_PER_DAY);
    }
}

#[test]
fn a_fetch_wildcard_is_the_venues_own_bar_series_at_that_interval_and_never_funding() {
    let mut sourced = bar(Venue::Binance, "SOLUSDT", "1h");
    sourced.source = Some("aggtrades".to_string());
    let listed = vec![
        bar(Venue::Binance, "BTCUSDT", "1h"),
        bar(Venue::Binance, "BTCUSDT.P", "1h"),
        bar(Venue::Binance, "BTCUSDT", "4h"),
        bar(Venue::Binance, "BTCUSDT.P", "funding"),
        series(StoreKindId::PerpMetrics, Venue::Binance, "ETHUSDT.P", None),
        series(StoreKindId::Trade, Venue::Binance, "ETHUSDT", None),
        bar(Venue::Bybit, "BTCUSDT", "1h"),
        sourced,
    ];
    let entries = plan("fetch:binance:*:1h,fetch:oanda:EURUSD:5s,fetch:binance:BTCUSDT:1h").entries;
    let (asked, _) = fetch_targets(&entries, &listed, &|_, stored| Some(stored.to_string()));
    let words: Vec<String> = asked
        .iter()
        .map(|t| format!("{}:{}:{}", t.venue.word(), t.symbol, t.interval.word().as_str()))
        .collect();
    assert_eq!(
        words,
        ["binance:BTCUSDT:1h", "binance:BTCUSDT.P:1h", "oanda:EURUSD:5s"],
        "the sourced lane, the other interval, funding, the other kinds and venues are not asked; a named \
         series the wildcard already covers is asked once"
    );
}

#[test]
fn an_interval_wildcard_is_every_bar_step_the_backfill_takes_and_never_funding() {
    let listed = vec![
        bar(Venue::Binance, "BTCUSDT", "1h"),
        bar(Venue::Binance, "BTCUSDT", "4h"),
        bar(Venue::Binance, "BTCUSDT", "1w"),
        bar(Venue::Binance, "BTCUSDT.P", "funding"),
        bar(Venue::Binance, "BTCUSDT.P", "1m"),
        series(StoreKindId::Quote, Venue::Binance, "ETHUSDT", None),
    ];
    let words = |list: &str| -> Vec<String> {
        fetch_targets(&plan(list).entries, &listed, &|_, stored| Some(stored.to_string()))
            .0
            .iter()
            .map(|t| format!("{}:{}", t.symbol, t.interval.word().as_str()))
            .collect()
    };
    assert_eq!(words("fetch:binance:*:*"), ["BTCUSDT:1h", "BTCUSDT:4h", "BTCUSDT.P:1m"]);
    assert_eq!(
        words("fetch:binance:BTCUSDT.P:*"),
        ["BTCUSDT.P:1m"],
        "a named symbol's `*` skips funding too"
    );
}

#[test]
fn a_wildcard_asks_by_the_kept_rows_user_name() {
    let listed = vec![bar(Venue::Hyperliquid, "XYZ-TSLAUSDC.P", "1h")];
    let entries = plan("fetch:hyperliquid:*:1h").entries;
    let (asked, _) =
        fetch_targets(&entries, &listed, &|_, stored| Some(stored.replacen('-', ":", 1)));
    assert_eq!(asked[0].symbol, "XYZ:TSLAUSDC.P");
}

/// **A wildcard skips what the venue delisted**: a stored series whose venue's kept list has no row is not asked (no
/// fetch could answer: the CI box's binance `GUAUSDT.P` and four more failed every night from 2026-12-17) and is named once
/// for the run's line, whatever its intervals; a series named in full is still asked.
#[test]
fn a_wildcard_skips_a_series_the_venue_no_longer_lists_and_names_it_once() {
    let listed = vec![
        bar(Venue::Binance, "BTCUSDT.P", "1h"),
        bar(Venue::Binance, "GUAUSDT.P", "1h"),
        bar(Venue::Binance, "GUAUSDT.P", "4h"),
    ];
    let kept = |_: Venue, stored: &str| (stored != "GUAUSDT.P").then(|| stored.to_string());
    let (asked, unlisted) = fetch_targets(
        &plan("fetch:binance:*:*,fetch:binance:GUAUSDT.P:1h").entries,
        &listed,
        &kept,
    );
    let words: Vec<String> =
        asked.iter().map(|t| format!("{}:{}", t.symbol, t.interval.word().as_str())).collect();
    assert_eq!(words, ["BTCUSDT.P:1h", "GUAUSDT.P:1h"], "the one named in full is still asked");
    assert_eq!(unlisted, ["binance:GUAUSDT.P"]);
}

#[test]
fn an_import_wildcard_is_every_stored_dukascopy_instrument_with_its_dividing_bar_steps() {
    let mut recorded = series(StoreKindId::Quote, Venue::Dukascopy, "GBPUSD", None);
    recorded.source = Some("recorder".to_string());
    let mut recorded_bars = bar(Venue::Dukascopy, "EURUSD", "5m");
    recorded_bars.source = Some("recorder".to_string());
    let listed = vec![
        series(StoreKindId::Quote, Venue::Dukascopy, "AAPL.CFD", None),
        series(StoreKindId::Quote, Venue::Dukascopy, "EURUSD", None),
        bar(Venue::Dukascopy, "EURUSD", "1h"),
        bar(Venue::Dukascopy, "EURUSD", "1m"),
        bar(Venue::Dukascopy, "EURUSD", "7m"),
        recorded_bars,
        recorded,
        bar(Venue::Oanda, "EURUSD", "1m"),
    ];
    let entries = plan("import:dukascopy-bi5:*").entries;
    assert_eq!(
        import_targets(&entries, &listed),
        vec![
            RenewImport { stored: "AAPL.CFD".to_string(), bars: Vec::new() },
            RenewImport {
                stored: "EURUSD".to_string(),
                bars: vec!["1m".to_string(), "1h".to_string()]
            },
        ],
        "a recorder-only instrument is not the archive's; `7m` does not divide a day and a recorder lane is no \
         stored interval of the archive"
    );
}

/// **Every bar interval the store keeps is renewed** (the 2026-12-16 defect: only the finest four were): seven are two
/// import requests, four then three, the finest first, each one the verb's door takes; an instrument with no bar series
/// is one request, its ticks alone.
#[test]
fn an_instrument_with_seven_stored_intervals_is_renewed_at_all_seven_in_passes_the_verb_takes() {
    let mut listed: Vec<SeriesId> = ["1d", "4h", "1h", "30m", "15m", "5m", "1m"]
        .iter()
        .map(|step| bar(Venue::Dukascopy, "EURUSD", step))
        .collect();
    listed.push(series(StoreKindId::Quote, Venue::Dukascopy, "GBPUSD", None));
    let targets = import_targets(&plan("import:dukascopy-bi5:*").entries, &listed);
    let days = (20_000 * MS_PER_DAY, 20_002 * MS_PER_DAY);
    let specs = import_specs(&targets[0], "EURUSD", days);
    let passes: Vec<Vec<&str>> =
        specs.iter().map(|spec| spec.bars.iter().map(String::as_str).collect()).collect();
    assert_eq!(passes, [vec!["1m", "5m", "15m", "30m"], vec!["1h", "4h", "1d"]]);
    for spec in &specs {
        vike_datahub_client::archive::validate_import_spec(spec).expect("a request the door takes");
        assert_eq!((spec.from_day, spec.to_day), (Some(days.0), Some(days.1)));
    }
    let ticks_only = import_specs(&targets[1], "GBPUSD", days);
    assert_eq!(ticks_only.len(), 1);
    assert!(ticks_only[0].bars.is_empty());
}

/// **A run goes through the SAME backfill verb a client does**: each wildcard series once, over the last N days, with
/// the verb's read-back answering the rows, and a failing series counted and passed over.
#[test]
fn a_run_backfills_each_series_once_through_the_verb_and_goes_on_past_a_failure() {
    let store = Arc::new(vike_data::HistoryStoreMemory::new());
    let one = [Bar::ohlcv(1_700_000_000_000, 1.0, 1.0, 1.0, 1.0, 1.0)];
    for symbol in ["BTCUSDT", "ETHUSDT", "FAILUSDT"] {
        let origin = SeriesOrigin::venue(Venue::Binance);
        store.append_bars(origin, symbol, iv("1h"), &one, Some(symbol)).unwrap();
    }
    let calls: Arc<Mutex<Vec<AskedWindow>>> = Arc::default();
    let seen = Arc::clone(&calls);
    let collect: BackfillFn = Box::new(
        move |symbol: &str, interval: &str, start: i64, end: i64, _stop: &dyn Fn() -> bool| {
            seen.lock().unwrap().push((symbol.to_string(), interval.to_string(), start, end));
            if symbol == "FAILUSDT" {
                return Err("the venue said no".into());
            }
            Ok(2)
        },
    );
    let renewer = Renewer {
        plan: plan("fetch:binance:*:1h"),
        store: store as Arc<dyn HistoryStore + Send + Sync>,
        backfill: Some(Arc::new(BackfillTable::new(vec![("binance".to_string(), collect)]))),
        import: None,
        vikedata: None,
        request_name: stored_as_asked,
    };
    let now = 1_700_000_000_000 + 7 * MS_PER_DAY;
    let tally = renewer.run_once(now);
    assert_eq!(tally, RenewTally { series: 3, failed: 1, rows: 4 });
    let calls = calls.lock().unwrap();
    let asked: Vec<&str> = calls.iter().map(|(symbol, ..)| symbol.as_str()).collect();
    assert_eq!(asked, ["BTCUSDT", "ETHUSDT", "FAILUSDT"]);
    assert!(calls.iter().all(|(_, interval, start, end)| {
        interval == "1h" && *start == now - 3 * MS_PER_DAY && *end == now
    }));
}

/// **After each `fetch:` series the table's build of coarser bars runs over the fetch's window**, asked by the series'
/// store name (the real build decides which series feed one: OANDA's `5s`, `vike_backfill::bars_from_finer`'s
/// `FinerSource::of_fetch`). Its bars count with the fetch's rows, a build that fails leaves the fetch's outcome as it
/// was, and the built `1h` series is no `fetch:oanda:*:5s` target.
#[test]
fn each_fetch_is_followed_by_the_build_of_its_coarser_bars_over_its_window() {
    let store = Arc::new(vike_data::HistoryStoreMemory::new());
    let one = [Bar::ohlcv(1_700_000_000_000, 1.0, 1.0, 1.0, 1.0, 1.0)];
    for (symbol, interval) in [("EURUSD", "5s"), ("USDJPY", "5s"), ("EURUSD", "1h")] {
        let origin = SeriesOrigin::venue(Venue::Oanda);
        store.append_bars(origin, symbol, iv(interval), &one, Some(symbol)).unwrap();
    }
    let collect: BackfillFn =
        Box::new(|_: &str, _: &str, _: i64, _: i64, _: &dyn Fn() -> bool| Ok(2));
    type Built = (String, String, String, (i64, i64));
    let asked: Arc<Mutex<Vec<Built>>> = Arc::default();
    let seen = Arc::clone(&asked);
    let build: BarsFromFinerFn =
        Box::new(move |venue: &str, symbol: &str, interval: &str, window: (i64, i64)| {
            seen.lock().unwrap().push((venue.into(), symbol.into(), interval.into(), window));
            if symbol == "USDJPY" {
                return Err("no kept row".into());
            }
            Ok(10)
        });
    let table =
        BackfillTable::new(vec![("oanda".to_string(), collect)]).with_bars_from_finer(build);
    let renewer = Renewer {
        plan: plan("fetch:oanda:*:5s"),
        store: store as Arc<dyn HistoryStore + Send + Sync>,
        backfill: Some(Arc::new(table)),
        import: None,
        vikedata: None,
        request_name: stored_as_asked,
    };
    let now = 1_700_000_000_000 + 7 * MS_PER_DAY;
    let tally = renewer.run_once(now);
    assert_eq!(tally, RenewTally { series: 2, failed: 0, rows: 2 + 10 + 2 });
    let window = (now - 3 * MS_PER_DAY, now);
    let asked_for =
        |symbol: &str| -> Built { ("oanda".into(), symbol.into(), "5s".into(), window) };
    assert_eq!(*asked.lock().unwrap(), [asked_for("EURUSD"), asked_for("USDJPY")]);
}

/// **The Coinbase entry is ONE `Backfill` of the `coinbase` vendor row**, the pair at `1d` over the last N days with no
/// market, through the same verb a client's `data history fetch coinbase:USDT-USD:1d` reaches; a build without the
/// row is one failed series, and a list without the entry never asks it.
#[test]
fn the_coinbase_entry_asks_its_vendor_row_once_over_the_runs_days() {
    let asked: Arc<Mutex<Vec<VendorAsked>>> = Arc::default();
    let seen = Arc::clone(&asked);
    let row: crate::backfill::VendorFn = Box::new(move |ask, _stop| {
        let market = ask.market.map(str::to_string);
        let (symbol, interval) = (ask.symbol.to_string(), ask.interval.to_string());
        seen.lock().unwrap().push((market, symbol, interval, ask.start, ask.end));
        Ok(2)
    });
    let (vendor, symbol, interval) = DATAHUB_RENEW_COINBASE_SERIES;
    let table = Arc::new(BackfillTable::new(Vec::new()).with_vendor(vendor, row));
    let renewer = |list: &str, backfill: Option<Arc<BackfillTable>>| Renewer {
        plan: plan(list),
        store: Arc::new(vike_data::HistoryStoreMemory::new())
            as Arc<dyn HistoryStore + Send + Sync>,
        backfill,
        import: None,
        vikedata: None,
        request_name: stored_as_asked,
    };
    let now = 1_700_000_000_000;
    let tally = renewer(DATAHUB_RENEW_COINBASE, Some(Arc::clone(&table))).run_once(now);
    assert_eq!(tally, RenewTally { series: 1, failed: 0, rows: 2 });
    let want = (None, symbol.to_string(), interval.to_string(), now - 3 * MS_PER_DAY, now);
    assert_eq!(*asked.lock().unwrap(), [want]);

    let tally = renewer(DATAHUB_RENEW_COINBASE, None).run_once(now);
    assert_eq!(tally, RenewTally { series: 1, failed: 1, rows: 0 }, "no collector table");
    let tally = renewer("vikedata:hyperliquid", Some(table)).run_once(now);
    assert_eq!(tally.series, 1, "only the data.vike.io entry, which has no pass here");
    assert_eq!(asked.lock().unwrap().len(), 1, "a list without the entry never asks the row");
}

/// `vike-config` restates the Coinbase entry's backfill because it cannot name the provider: held to it here.
#[cfg(feature = "backfill-serve")]
#[test]
fn the_coinbase_entrys_series_is_the_providers() {
    use vike_backfill::coinbase::{INTERVAL, PRODUCT, VENDOR};
    assert_eq!(DATAHUB_RENEW_COINBASE_SERIES, (VENDOR, PRODUCT, INTERVAL));
}

/// **The data.vike.io entry runs its pass once per run**, with the run's clock and day count, and counts each fetch
/// the pass reports as one series; a pass that fetched nothing, or a build with none, is one failed series. A list
/// without the entry never calls the pass.
#[test]
fn the_vikedata_entry_runs_its_pass_once_and_counts_each_fetch() {
    let asked: Arc<Mutex<Vec<(i64, u32)>>> = Arc::default();
    let pass_reporting = |outcome: Result<(), String>| -> VikedataPass {
        let asked = Arc::clone(&asked);
        Box::new(
            move |now_ms: i64, days: u32, report: &mut dyn FnMut(String, Result<u64, String>)| {
                asked.lock().unwrap().push((now_ms, days));
                report("vikedata:hyperliquid BTC bars 1h".to_string(), Ok(24));
                report("vikedata:hyperliquid MEME funding".to_string(), Err("it said no".into()));
                outcome.clone()
            },
        )
    };
    let renewer = |list: &str, vikedata: Option<VikedataPass>| Renewer {
        plan: plan(list),
        store: Arc::new(vike_data::HistoryStoreMemory::new())
            as Arc<dyn HistoryStore + Send + Sync>,
        backfill: None,
        import: None,
        vikedata,
        request_name: stored_as_asked,
    };
    let now = 1_700_000_000_000;

    let tally = renewer("vikedata:hyperliquid", Some(pass_reporting(Ok(())))).run_once(now);
    assert_eq!(tally, RenewTally { series: 2, failed: 1, rows: 24 });
    assert_eq!(*asked.lock().unwrap(), [(now, 3)], "once, with the run's clock and its days");

    let failing = Some(pass_reporting(Err("no key".into())));
    let tally = renewer("vikedata:hyperliquid", failing).run_once(now);
    assert_eq!(
        tally,
        RenewTally { series: 3, failed: 2, rows: 24 },
        "the pass's failure is a series"
    );

    let tally = renewer("vikedata:hyperliquid", None).run_once(now);
    assert_eq!(tally, RenewTally { series: 1, failed: 1, rows: 0 }, "no pass in this build");

    asked.lock().unwrap().clear();
    let tally = renewer("fetch:binance:*:1h", Some(pass_reporting(Ok(())))).run_once(now);
    assert_eq!(tally, RenewTally::default());
    assert!(asked.lock().unwrap().is_empty(), "a list without the entry never calls the pass");
}

/// **The data.vike.io entry widens no wildcard**: beside it, a `*` still matches bar series only, never a funding
/// series the store keeps, and the entry itself is no fetch or import target (its funding is the
/// `config.vikedata_hl_funding` row's, read by its pass).
#[test]
fn the_vikedata_entry_widens_no_wildcard_to_funding() {
    let listed = vec![
        bar(Venue::Hyperliquid, "BTCUSDC.P", "1h"),
        bar(Venue::Hyperliquid, "BTCUSDC.P", "funding"),
        series(StoreKindId::PerpMetrics, Venue::Hyperliquid, "BTCUSDC.P", None),
        series(StoreKindId::Cohort, Venue::Hyperliquid, "BTCUSDC.P", None),
    ];
    let stored_name = |_: Venue, stored: &str| Some(stored.to_string());
    let entries = plan("vikedata:hyperliquid, fetch:hyperliquid:*:*").entries;
    let asked: Vec<String> = fetch_targets(&entries, &listed, &stored_name)
        .0
        .iter()
        .map(|t| format!("{}:{}", t.symbol, t.interval.word().as_str()))
        .collect();
    assert_eq!(asked, ["BTCUSDC.P:1h"]);
    let alone = plan("vikedata:hyperliquid").entries;
    assert!(fetch_targets(&alone, &listed, &stored_name).0.is_empty());
    assert!(import_targets(&alone, &listed).is_empty());
}
