use super::*;
use crate::archive_import::ArchiveLane;
use crate::venues::dukascopy::archive::DukascopyLane;
use crate::venues::dukascopy::archive_quote_commit_key;
use vike_marketdata::TickQuote;

const DUKASCOPY: FinerSource = FinerSource::Dukascopy1m;
const OANDA: FinerSource = FinerSource::Oanda5s;
const SYMBOL: &str = "EURUSD";
const H: i64 = 3_600_000;
/// Sunday 2024-01-07 00:00 UTC: Monday's FX day opens on it at 22:00 UTC (17:00 New York).
const SUNDAY: i64 = 19_729 * MS_PER_DAY;
const THURSDAY: i64 = SUNDAY - 3 * MS_PER_DAY;
const MONDAY: i64 = SUNDAY + MS_PER_DAY;
const TUESDAY: i64 = SUNDAY + 2 * MS_PER_DAY;
const WEDNESDAY: i64 = SUNDAY + 3 * MS_PER_DAY;
/// What OANDA's bars are built at.
const OANDA_STEPS: [&str; 6] = ["1m", "5m", "15m", "1h", "4h", "1d"];

fn iv(word: &str) -> BarInterval {
    BarInterval::from_word(word).unwrap()
}

fn day_range(day: i64) -> TimestampRange {
    TimestampRange::of(day, day + MS_PER_DAY - 1)
}

/// Irregular quotes over `[from, to)`, 7 to 56 seconds apart, the mid moving by whole 0.00001 steps, none inside
/// `[gap.0, gap.1)`.
fn ticks(from: i64, to: i64, gap: (i64, i64)) -> Vec<TickQuote> {
    let mut out = Vec::new();
    let (mut ts, mut k) = (from, 0_i64);
    while ts < to {
        if !(gap.0..gap.1).contains(&ts) {
            let bid = 1.1 + ((k * 104_729) % 2_000) as f64 * 1e-5;
            out.push(TickQuote {
                symbol: SYMBOL.into(),
                ..vike_marketdata::test_support::quote(ts, bid, bid + 2e-5)
            });
        }
        ts += 7_000 + (k * 7_919 % 50) * 1_000;
        k += 1;
    }
    out
}

/// Bars with their prices and volume as bits.
fn bits(bars: &[Bar]) -> Vec<(i64, [u64; 5])> {
    bars.iter()
        .map(|b| (b.timestamp, [b.open, b.high, b.low, b.close, b.volume].map(f64::to_bits)))
        .collect()
}

/// Every stored bar of `source`'s venue at `interval`, as bits.
fn bars_bits(
    hist: &HistoryStoreDataFusion,
    source: FinerSource,
    interval: BarInterval,
) -> Vec<(i64, [u64; 5])> {
    bits(&hist.load_bars(source.origin(), SYMBOL, interval, TimestampRange::all()).unwrap())
}

#[test]
fn only_whole_finer_steps_dividing_a_day_are_built() {
    for word in ["5m", "15m", "30m", "1h", "4h", "1d"] {
        assert!(DUKASCOPY.builds(iv(word)), "{word}");
    }
    for word in ["30s", "90s", "1m", "7m", "2d", "1w", "1M", "60t"] {
        assert!(!DUKASCOPY.builds(iv(word)), "{word}");
    }
    for word in ["10s", "30s", "1m", "5m", "15m", "1h", "4h", "1d"] {
        assert!(OANDA.builds(iv(word)), "{word}");
    }
    for word in ["1s", "5s", "7s", "2d", "1w", "60t"] {
        assert!(!OANDA.builds(iv(word)), "{word}");
    }
    assert_eq!(FinerSource::of_venue("dukascopy"), Some(DUKASCOPY));
    assert_eq!(FinerSource::of_venue("oanda"), Some(OANDA));
    assert_eq!(FinerSource::of_venue("binance"), None);
    assert_eq!(FinerSource::of_fetch("oanda", "5s"), Some(OANDA), "a fetch tops OANDA's 5s up");
    assert_eq!(FinerSource::of_fetch("oanda", "1h"), None);
    assert_eq!(FinerSource::of_fetch("dukascopy", "1m"), None, "its import does");
}

/// **Dukascopy's built rows keep the key and the line they had before the build took a source**, byte for byte: the
/// store holds rows under that key, and `--produced-by dukascopy-from-1m` finds them by it.
#[test]
fn the_built_keys_and_the_line_keep_their_spelling() {
    assert_eq!(
        from_finer_commit_key(DUKASCOPY, SYMBOL, "5m", 1, 2),
        "dukascopy-from-1m:EURUSD:5m:1-2"
    );
    assert_eq!(from_finer_commit_key(OANDA, SYMBOL, "1h", 1, 2), "oanda-from-5s:EURUSD:1h:1-2");
    let report = BarsFromFiner {
        source: DUKASCOPY,
        symbol: SYMBOL.to_string(),
        interval: iv("5m"),
        spans: 1,
        to_write: 12,
        written: 0,
        stored: 1,
        short: 1,
    };
    assert_eq!(
        report.line(),
        "dukascopy EURUSD 5m from 1m: 1 spans to build (12 bars), 0 written; 1 spans already hold 5m bars (kept), \
         1 whose 1m bars do not cover every UTC day (left)"
    );
}

/// **The comparison the owner asked for**: three UTC days of an FX pair's ticks (Sunday from the 22:00 UTC open,
/// Monday with a two-hour hole, Tuesday whole) build their bars through the tick path (the archive import's own
/// `derive_bars`); a second store holding only those days' `1m` bars, under the keys the ticks' `1m` bars spend, builds
/// the same intervals here. Every bar is the same, bit for bit, open, high, low, close AND volume: a Dukascopy bar's
/// volume is its tick count, an integer, so the `1m` counts sum to it exactly. The FX `4h` and `1d` are cut by
/// the market's day in both, and the FX day that opens Tuesday 22:00 UTC needs Wednesday, which neither store holds.
#[test]
fn bars_built_from_1m_equal_the_ticks_bars_bit_for_bit() {
    let fx = vike_venues::session::FX_WEEK;
    let minute = DUKASCOPY.interval();
    let days = [
        (SUNDAY, ticks(SUNDAY + 22 * H, SUNDAY + MS_PER_DAY, (0, 0))),
        (MONDAY, ticks(MONDAY, MONDAY + MS_PER_DAY, (MONDAY + 3 * H, MONDAY + 5 * H + 600_000))),
        (TUESDAY, ticks(TUESDAY, TUESDAY + MS_PER_DAY, (0, 0))),
    ];
    let coarser: Vec<BarInterval> = ["5m", "15m", "1h", "4h", "1d"].map(iv).to_vec();
    let (_dir_a, from_ticks) = crate::test_support::store();
    for (day, rows) in &days {
        let key = archive_quote_commit_key(SYMBOL, *day, day + MS_PER_DAY - 1);
        from_ticks.append_quotes(ORIGIN, SYMBOL, rows, Some(&key)).unwrap();
    }
    let lane = DukascopyLane::new(SYMBOL).in_market(fx);
    for (day, _) in &days {
        for interval in std::iter::once(minute).chain(coarser.iter().copied()) {
            lane.derive_bars(&from_ticks, interval, day_range(*day)).unwrap();
        }
    }
    let (_dir_b, from_minutes) = crate::test_support::store();
    for (day, _) in &days {
        let minutes = from_ticks.load_bars(ORIGIN, SYMBOL, minute, day_range(*day)).unwrap();
        let key = resample_commit_key(SYMBOL, "1m", day_range(*day));
        from_minutes.append_bars(ORIGIN, SYMBOL, minute, &minutes, Some(&key)).unwrap();
    }
    let window = (SUNDAY, TUESDAY);
    let reports =
        bars_from_finer(&from_minutes, DUKASCOPY, SYMBOL, &fx, &coarser, window, false).unwrap();
    for (interval, report) in coarser.iter().zip(&reports) {
        let want = bars_bits(&from_ticks, DUKASCOPY, *interval);
        let got = bars_bits(&from_minutes, DUKASCOPY, *interval);
        assert!(!want.is_empty(), "{interval}: the ticks built no bar");
        assert_eq!(got, want, "{interval}: {}", report.line());
        assert_eq!((report.written, report.to_write, report.stored), (want.len(), want.len(), 0));
    }
    let day = |i: usize| bars_bits(&from_minutes, DUKASCOPY, iv("1d"))[i].0;
    assert_eq!(
        (day(0), day(1)),
        (SUNDAY + 22 * H, MONDAY + 22 * H),
        "Monday's and Tuesday's FX days"
    );
    assert_eq!(
        reports[4].short, 1,
        "Wednesday's FX day opens on Tuesday's minutes and needs Wednesday's"
    );
    assert_eq!(
        intervals_from_finer(&from_minutes, DUKASCOPY, SYMBOL).unwrap(),
        coarser,
        "finest first, `1m` itself not"
    );
}

/// **A span already holding bars is kept, a day the `1m` keys cover in part is left, and the ticks never write beside
/// the built bars**: Monday's `5m` are stored, Tuesday's `1m` are whole, Wednesday's key covers half of it. A rehearsal
/// writes nothing; a stop that spent Tuesday's resample key and wrote no bar is built over; a re-run writes nothing;
/// Tuesday's ticks arriving afterwards derive no `5m` bar, its key being spent.
#[test]
fn a_stored_span_is_kept_a_short_day_left_and_the_ticks_never_write_twice() {
    let five = iv("5m");
    let fx = vike_venues::session::FX_WEEK;
    let (_dir, hist) = crate::test_support::store();
    let minute = |ts: i64| Bar::ohlcv(ts, 1.1, 1.2, 1.0, 1.15, 3.0);
    for (day, covered) in [(MONDAY, MS_PER_DAY), (TUESDAY, MS_PER_DAY), (WEDNESDAY, 12 * H)] {
        let bars: Vec<Bar> = (0..60).map(|m| minute(day + 9 * H + m * 60_000)).collect();
        let key = resample_commit_key(SYMBOL, "1m", TimestampRange::of(day, day + covered - 1));
        hist.append_bars(ORIGIN, SYMBOL, DUKASCOPY.interval(), &bars, Some(&key)).unwrap();
    }
    let ticks_bars = [Bar::ohlcv(MONDAY + 9 * H, 1.1, 1.1, 1.1, 1.1, 1.0)];
    let monday_key = resample_commit_key(SYMBOL, "5m", day_range(MONDAY));
    hist.append_bars(ORIGIN, SYMBOL, five, &ticks_bars, Some(&monday_key)).unwrap();
    let window = (MONDAY, WEDNESDAY);
    let build = |dry_run: bool| {
        bars_from_finer(&hist, DUKASCOPY, SYMBOL, &fx, &[five], window, dry_run).unwrap().remove(0)
    };

    let rehearsal = build(true);
    let counts = |r: &BarsFromFiner| (r.spans, r.to_write, r.written, r.stored, r.short);
    assert_eq!(counts(&rehearsal), (1, 12, 0, 1, 1), "{}", rehearsal.line());
    assert_eq!(bars_bits(&hist, DUKASCOPY, five).len(), 1, "a rehearsal writes nothing");

    let series = SeriesId::per_symbol(StoreKindId::Bar, ORIGIN, SYMBOL, Some(five));
    let tuesday_key = resample_commit_key(SYMBOL, "5m", day_range(TUESDAY));
    hist.spend_keys_without_rows(&series, &[tuesday_key.as_str()]).unwrap();
    let done = build(false);
    assert_eq!(counts(&done), (1, 12, 12, 1, 1), "{}", done.line());
    let stored = hist.load_bars(ORIGIN, SYMBOL, five, TimestampRange::all()).unwrap();
    assert_eq!(stored.len(), 13);
    let at = |i: usize| (stored[i].timestamp, stored[i].open, stored[i].volume);
    assert_eq!(at(0), (MONDAY + 9 * H, 1.1, 1.0), "Monday's bar is kept as it was");
    assert_eq!(at(1), (TUESDAY + 9 * H, 1.1, 15.0), "five minutes of three ticks");
    let keys = hist.series_commits(&series).unwrap();
    let last = TUESDAY + 9 * H + 55 * 60_000;
    let own = from_finer_commit_key(DUKASCOPY, SYMBOL, "5m", TUESDAY + 9 * H, last);
    assert!(keys.contains(&own), "{keys:?}");
    assert!(keys.iter().any(|k| k.starts_with("dukascopy-from-1m:")), "`--produced-by` names them");

    let again = build(false);
    assert_eq!(counts(&again), (0, 0, 0, 2, 1), "{}", again.line());

    let tuesday_ticks = ticks(TUESDAY + 9 * H, TUESDAY + 10 * H, (0, 0));
    let key = archive_quote_commit_key(SYMBOL, TUESDAY, TUESDAY + MS_PER_DAY - 1);
    hist.append_quotes(ORIGIN, SYMBOL, &tuesday_ticks, Some(&key)).unwrap();
    let lane = DukascopyLane::new(SYMBOL).in_market(fx);
    assert_eq!(lane.derive_bars(&hist, five, day_range(TUESDAY)).unwrap(), 0);
    assert_eq!(bars_bits(&hist, DUKASCOPY, five).len(), 13, "no bar written twice");
}

// ── OANDA from `5s` ───────────────────────────────────────────────────────────────────────────

/// OANDA-like `5s` bars over `[from, to)`: one every five seconds but every third missing (no price change, no
/// candle), prices on the 0.00001 grid, an integer tick volume.
fn five_seconds(from: i64, to: i64) -> Vec<Bar> {
    (from / 5_000..to / 5_000)
        .filter(|k| k % 3 != 1)
        .map(|k| {
            let mid = 1.1 + ((k * 104_729) % 2_000) as f64 * 1e-5;
            let spread = (k % 7) as f64 * 1e-5;
            Bar::ohlcv(
                k * 5_000,
                mid,
                mid + spread,
                mid - spread,
                mid + spread / 2.0,
                (1 + k % 13) as f64,
            )
        })
        .collect()
}

/// Store one UTC day's `5s` bars under the key OANDA's day-chunk fetch spends for it.
fn store_5s(hist: &HistoryStoreDataFusion, day: i64, bars: &[Bar]) {
    let key = commit_key("oanda", SYMBOL, "5s", day, day + MS_PER_DAY - 1);
    hist.append_bars(OANDA.origin(), SYMBOL, OANDA.interval(), bars, Some(&key)).unwrap();
}

/// Thursday 2024-01-04 to Tuesday 2024-01-09 of an FX pair's `5s` bars, as the fetch stores them: Friday until the
/// 22:00 UTC close, NO Saturday (no bar and no key, as the stored series has none), Sunday from the 22:00 UTC open,
/// Monday with a two-hour hole. Returns every bar stored.
fn oanda_week(hist: &HistoryStoreDataFusion) -> Vec<Bar> {
    let friday = THURSDAY + MS_PER_DAY;
    let monday =
        [five_seconds(MONDAY, MONDAY + 3 * H), five_seconds(MONDAY + 5 * H, MONDAY + MS_PER_DAY)]
            .concat();
    let days = [
        (THURSDAY, five_seconds(THURSDAY, THURSDAY + MS_PER_DAY)),
        (friday, five_seconds(friday, friday + 22 * H)),
        (SUNDAY, five_seconds(SUNDAY + 22 * H, SUNDAY + MS_PER_DAY)),
        (MONDAY, monday),
        (TUESDAY, five_seconds(TUESDAY, TUESDAY + MS_PER_DAY)),
    ];
    for (day, bars) in &days {
        store_5s(hist, *day, bars);
    }
    days.into_iter().flat_map(|(_, bars)| bars).collect()
}

/// **The straight fold the built bars must equal**, written out rather than through `resample_in`: each `5s` bar into
/// the bar opening at `open(ts)`, first open, highest high, lowest low, last close, summed volume.
fn fold(five: &[Bar], open: impl Fn(i64) -> i64) -> Vec<(i64, [u64; 5])> {
    let mut out: Vec<Bar> = Vec::new();
    for b in five {
        let at = open(b.timestamp);
        match out.last_mut() {
            Some(last) if last.timestamp == at => {
                last.high = last.high.max(b.high);
                last.low = last.low.min(b.low);
                last.close = b.close;
                last.volume += b.volume;
            }
            _ => out.push(Bar::ohlcv(at, b.open, b.high, b.low, b.close, b.volume)),
        }
    }
    bits(&out)
}

/// The open of the bar of `interval` a `5s` bar at `ts` folds into, in January: on the epoch grid up to `1h`, from the
/// FX day's 22:00 UTC open (17:00 New York, winter time) above it.
fn january_open(interval: BarInterval, ts: i64) -> i64 {
    let step = interval.step_ms().unwrap();
    if step > H { (ts - 22 * H).div_euclid(step) * step + 22 * H } else { ts - ts.rem_euclid(step) }
}

/// **OANDA's bars built from its `5s` bars are their straight fold, the `4h` and `1d` cut by the FX day**: a week with
/// a Saturday the series holds no bar and no key of builds every interval exactly as the fold of the `5s` bars, the
/// `1d` opening at 22:00 UTC (Thursday's, Sunday's and Monday's FX days), nothing on the weekend. The two FX spans
/// that touch a Wednesday the series does not hold (before Thursday, after Tuesday) are left short; a second run
/// writes nothing.
#[test]
fn oanda_bars_built_from_5s_are_a_straight_fold_cut_by_the_fx_day() {
    let fx = vike_venues::session::FX_WEEK;
    let (_dir, hist) = crate::test_support::store();
    let five = oanda_week(&hist);
    let intervals: Vec<BarInterval> = OANDA_STEPS.map(iv).to_vec();
    let window = (THURSDAY, TUESDAY);
    let reports = bars_from_finer(&hist, OANDA, SYMBOL, &fx, &intervals, window, false).unwrap();
    let wednesday_before = THURSDAY - MS_PER_DAY;
    for (interval, report) in intervals.iter().zip(&reports) {
        let cut = interval.step_ms().unwrap() > H;
        let mut want = fold(&five, |ts| january_open(*interval, ts));
        if cut {
            want.retain(|(ts, _)| ![wednesday_before + 22 * H, TUESDAY + 22 * H].contains(ts));
        }
        let got = bars_bits(&hist, OANDA, *interval);
        assert_eq!(got, want, "{interval}: {}", report.line());
        assert_eq!(
            (report.written, report.stored, report.short),
            (want.len(), 0, if cut { 2 } else { 0 }),
            "{}",
            report.line()
        );
        let weekend = (THURSDAY + MS_PER_DAY + 22 * H)..(SUNDAY + 22 * H);
        assert!(got.iter().all(|(ts, _)| !weekend.contains(ts)), "{interval}: a weekend bar");
    }
    let opens: Vec<i64> = bars_bits(&hist, OANDA, iv("1d")).iter().map(|(ts, _)| *ts).collect();
    assert_eq!(opens, [THURSDAY + 22 * H, SUNDAY + 22 * H, MONDAY + 22 * H], "the FX days");
    assert_eq!(intervals_from_finer(&hist, OANDA, SYMBOL).unwrap(), intervals, "finest first");

    let before: Vec<_> = intervals.iter().map(|iv| bars_bits(&hist, OANDA, *iv)).collect();
    let again = bars_from_finer(&hist, OANDA, SYMBOL, &fx, &intervals, window, false).unwrap();
    assert!(again.iter().all(|r| r.written == 0 && r.spans == 0), "{again:?}");
    let after: Vec<_> = intervals.iter().map(|iv| bars_bits(&hist, OANDA, *iv)).collect();
    assert_eq!(after, before, "a second run writes nothing");
}

/// **The nightly step builds only the days the fetch topped up**: after a build of the week, Wednesday's `5s` bars
/// arrive and a run over Wednesday alone builds that UTC day of each interval and the FX spans it completes (Tuesday's
/// 22:00 `4h` and `1d`), touching no other day. An empty marker holds its day as a key does, and a fetch of a built
/// interval over a built day asks the venue for nothing.
#[test]
fn a_nightly_build_builds_only_the_topped_up_days() {
    let fx = vike_venues::session::FX_WEEK;
    let (_dir, hist) = crate::test_support::store();
    let mut five = oanda_week(&hist);
    let intervals: Vec<BarInterval> = OANDA_STEPS.map(iv).to_vec();
    bars_from_finer(&hist, OANDA, SYMBOL, &fx, &intervals, (THURSDAY, TUESDAY), false).unwrap();
    let before: Vec<_> = intervals.iter().map(|iv| bars_bits(&hist, OANDA, *iv)).collect();

    let wednesday = five_seconds(WEDNESDAY, WEDNESDAY + MS_PER_DAY);
    store_5s(&hist, WEDNESDAY, &wednesday);
    five.extend(wednesday);
    let nightly = (WEDNESDAY + 2 * H, WEDNESDAY + 20 * H);
    let reports = bars_from_finer(&hist, OANDA, SYMBOL, &fx, &intervals, nightly, false).unwrap();
    let counts: Vec<(usize, usize, usize)> =
        reports.iter().map(|r| (r.spans, r.stored, r.short)).collect();
    assert_eq!(
        counts,
        [(1, 0, 0), (1, 0, 0), (1, 0, 0), (1, 0, 0), (6, 0, 1), (1, 0, 1)],
        "Wednesday's UTC day; its FX day from Tuesday 22:00, the next one needing Thursday"
    );
    for ((interval, kept), report) in intervals.iter().zip(&before).zip(&reports) {
        let got = bars_bits(&hist, OANDA, *interval);
        assert!(kept.iter().all(|bar| got.contains(bar)), "{interval}: a bar changed");
        let new: Vec<i64> =
            got.iter().filter(|bar| !kept.contains(bar)).map(|(ts, _)| *ts).collect();
        assert_eq!(new.len(), report.written, "{interval}");
        assert!(new.iter().all(|ts| (TUESDAY + 22 * H..WEDNESDAY + MS_PER_DAY).contains(ts)));
        let want: Vec<_> = fold(&five, |ts| january_open(*interval, ts))
            .into_iter()
            .filter(|(ts, _)| new.contains(ts))
            .collect();
        let built: Vec<_> = got.into_iter().filter(|(ts, _)| new.contains(ts)).collect();
        assert_eq!(built, want, "{interval}: the fold of the topped-up 5s bars");
    }

    // The Wednesday before Thursday held no bar: its empty marker makes it held, and Thursday's FX day opening on it
    // is built.
    let marker = format!(
        "{}{EMPTY_MARKER_SUFFIX}",
        commit_key("oanda", SYMBOL, "5s", THURSDAY - MS_PER_DAY, THURSDAY - 1)
    );
    let series =
        SeriesId::per_symbol(StoreKindId::Bar, OANDA.origin(), SYMBOL, Some(OANDA.interval()));
    hist.spend_keys_without_rows(&series, &[marker.as_str()]).unwrap();
    let thursday = (THURSDAY - MS_PER_DAY, THURSDAY);
    let reports =
        bars_from_finer(&hist, OANDA, SYMBOL, &fx, &[iv("4h"), iv("1d")], thursday, false).unwrap();
    assert_eq!(reports.iter().map(|r| r.written).collect::<Vec<_>>(), [1, 1], "{reports:?}");

    // A fetch of a built interval over a built day finds the day's key spent and asks the venue for nothing.
    let mut asked = 0;
    let fetched = crate::klines::ingest_klines_chunked(
        &hist,
        "oanda",
        SYMBOL,
        "1h",
        (MONDAY, MONDAY + MS_PER_DAY - 1),
        1,
        WEDNESDAY + 30 * MS_PER_DAY,
        &|| false,
        |_, _, _, _| {
            asked += 1;
            Ok(Vec::new())
        },
    )
    .unwrap();
    assert_eq!((asked, fetched.rows), (0, 0), "the built day is not fetched beside");
}
