//! Flush triggers (rows, age, UTC rollover, shutdown), overflow, and the book/depth/equity lanes.

use super::*;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;
use vike_model::{StoreKindId, StreamWord};

const DAY: i64 = 86_400_000;

fn sample(ts: i64, equity: f64, missing_prices: u32) -> EquitySample {
    EquitySample {
        timestamp: ts,
        // Not stored: a scan re-injects the series from its `symbol` argument.
        venue: vike_model::EquitySeries::Total,
        equity,
        realized: equity - 1.0,
        unrealized: 1.0,
        missing_prices,
    }
}

fn assert_quotes_bit_eq(want: &[TickQuote], got: &[TickQuote]) {
    assert_eq!(want.len(), got.len(), "quote count");
    for (i, (x, y)) in want.iter().zip(got).enumerate() {
        assert_eq!(x.timestamp, y.timestamp, "ts[{i}]");
        assert_eq!(x.bid.to_bits(), y.bid.to_bits(), "bid[{i}]");
        assert_eq!(x.ask.to_bits(), y.ask.to_bits(), "ask[{i}]");
        assert_eq!(x.bid_size.to_bits(), y.bid_size.to_bits(), "bid_size[{i}]");
        assert_eq!(x.ask_size.to_bits(), y.ask_size.to_bits(), "ask_size[{i}]");
    }
}

fn assert_trades_bit_eq(want: &[TickTrade], got: &[TickTrade]) {
    assert_eq!(want.len(), got.len(), "trade count");
    for (i, (x, y)) in want.iter().zip(got).enumerate() {
        assert_eq!(x.timestamp, y.timestamp, "ts[{i}]");
        assert_eq!(x.price.to_bits(), y.price.to_bits(), "price[{i}]");
        assert_eq!(x.size.to_bits(), y.size.to_bits(), "size[{i}]");
        assert_eq!(x.is_buyer_maker, y.is_buyer_maker, "is_buyer_maker[{i}]");
    }
}

/// Count `.parquet` files under a dir (recurses `date=` subdirs) — same helper shape as
/// `tests/hist_datafusion.rs`'s `count_parquets`, used to observe the rollover producing two
/// separate sealed parts.
fn count_parquets(dir: &std::path::Path) -> usize {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                n += count_parquets(&p);
            } else if p.extension().is_some_and(|x| x == "parquet") {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn flush_on_max_rows() {
    let (_dir, store) = open_store();
    let config = RecorderConfig { max_rows: 3, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    let sent = vec![quote(1_000, 100.0), quote(2_000, 100.5), quote(3_000, 101.0)];
    for q in &sent {
        sink.quote(InstrumentKey::new(Venue::Polymarket, "TOK"), q.clone());
    }

    // Bounded poll BEFORE any shutdown: this isolates the max-rows trigger itself. Polling
    // strictly before shutdown() is what proves the flush happened because the buffer hit
    // max_rows — shutdown's own flush-all would otherwise mask a broken max_rows path.
    let start = Instant::now();
    let got = loop {
        let got = store
            .scan_quotes(SeriesOrigin::venue(Venue::Polymarket), "TOK", TimestampRange::all())
            .unwrap();
        if got.len() >= sent.len() {
            break got;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "max-rows flush did not fire in time");
        thread::sleep(Duration::from_millis(50));
    };
    assert_quotes_bit_eq(&sent, &got);

    handle.shutdown();
}

#[test]
fn flush_on_age() {
    let (_dir, store) = open_store();
    let config =
        RecorderConfig { max_age: Duration::from_millis(200), ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    let sent = quote(5_000, 42.0);
    sink.quote(InstrumentKey::new(Venue::Polymarket, "TOK"), sent.clone());

    // Bounded poll: the writer's recv_timeout wakes at min(max_age, 1s) = 200ms, so the row
    // should be visible well within a couple of seconds without an explicit shutdown.
    let start = Instant::now();
    let got = loop {
        let got = store
            .scan_quotes(SeriesOrigin::venue(Venue::Polymarket), "TOK", TimestampRange::all())
            .unwrap();
        if !got.is_empty() {
            break got;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "age-based flush did not fire in time");
        thread::sleep(Duration::from_millis(20));
    };
    assert_quotes_bit_eq(&[sent], &got);

    handle.shutdown();
}

/// Final-review fix: `recv_timeout` returns `Ok` immediately whenever ANY series has a message
/// queued, so with N series multiplexed on one channel a steadily-active series must not starve
/// the age-flush pass for a quiet one. A busy series is flooded continuously (keeping `recv`
/// returning `Ok`, never `Err(Timeout)`) while a quiet series sits on a single old row with a
/// short `max_age`; the quiet row must still surface via `scan_quotes` within a bounded poll,
/// WHILE the busy series is still running (no shutdown involved) — this is what proves the age
/// scan runs on a wall-clock cadence, not only in the `Err(Timeout)` arm. Against the old
/// Timeout-only code the quiet row NEVER surfaces (recv essentially never times out here), so
/// this is a condition wait: the loop exits on the row being there, never on the clock, and the
/// deadline can only ever turn a hang into a named failure.
///
/// ⚠ **The busy series is a QUOTE tape flushed by `max_rows`, and both halves are load-bearing.**
/// It must share the quiet series' queue, which since the queues split by kind (`live_rec.rs`'s `Queue`)
/// means its kind: a busy TRADE tape (this test's shape until then) leaves the quote writer's queue
/// quiet, and the test passes against the Timeout-only code. And its buffer must never be `>= max_age`
/// old at the scan, which a flood alone made it: `flush_aged` then flushed it too, walking a `HashMap`
/// whose iteration order is `RandomState`-seeded per PROCESS, so on a coin flip the busy series' whole
/// commit ran BEFORE the quiet one's even began. Instrumented on the CI box (1,032 runs of the CI shape under
/// load), the slowest run decomposed as: age scan on time at +200 ms, then `BUSY rows=2040 append_ms=983`,
/// then `QUIET rows=1 append_ms=2008` — a single ONE-ROW commit costing 2 s because
/// `HistoryStoreDataFusion::commit_rows` fsyncs five times (WAL, parquet part, `date=` dir, manifest
/// tmp, series dir) and an fsync on that box costs 7 ms idle. None of that is the property under
/// test. A `max_rows` of 64 at one row a millisecond flushes the busy buffer every ~64 ms, so it is
/// always younger than the 200 ms `max_age` when the scan picks its stale buffers, and the quiet one is
/// the only one that pass commits, while the starvation condition is untouched: the shared QUEUE never
/// goes quiet.
#[test]
fn age_flush_fires_under_busy_other_series() {
    let (_dir, store) = open_store();
    let config = RecorderConfig {
        max_age: Duration::from_millis(200),
        max_rows: 64,
        ..RecorderConfig::default()
    };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    // Quiet series: one row, sent once, then never touched again.
    let quiet = quote(9_000, 7.0);
    sink.quote(InstrumentKey::new(Venue::Polymarket, "QUIET"), quiet.clone());

    // Busy series: flood a steady stream (faster than `wait`) onto the SAME queue so the writer's
    // `recv_timeout` keeps returning `Ok` — this is exactly the condition that starved the age flush
    // before the fix. Its `max_rows` flushes (see the doc above) keep its commit off the quiet
    // series' age pass without weakening that condition.
    let busy_sink = sink.clone();
    let busy_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let busy_stop_thread = busy_stop.clone();
    let busy = thread::spawn(move || {
        let mut i = 0i64;
        while !busy_stop_thread.load(Ordering::Relaxed) {
            busy_sink.quote(InstrumentKey::new(Venue::Polymarket, "BUSY"), quote(i, i as f64));
            i += 1;
            thread::sleep(Duration::from_millis(1));
        }
    });

    // Condition poll for the quiet series' row — must become visible while the busy stream is
    // STILL running (checked below), never via a shutdown-triggered flush-all.
    //
    // The deadline is [`REPORT_DEADLINE`], and it is doing the same job it does there: bounding
    // how long an ACTUALLY BROKEN writer takes to fail, not stating how long this should take.
    // It cannot manufacture a pass — the loop breaks only on the row being present — so the
    // failure it guards is "never", and against the Timeout-only writer no deadline is reached
    // by anything but the assert. The observation channel is a full DataFusion read (fresh
    // `SessionContext` + manifest re-read + parquet scan, measured at up to 1.2 s for ONE poll
    // under contention), so the poll interval is deliberately coarse: the test's own polling
    // competes with the writer thread it is waiting for.
    let start = Instant::now();
    let got = loop {
        let got = store
            .scan_quotes(SeriesOrigin::venue(Venue::Polymarket), "QUIET", TimestampRange::all())
            .unwrap();
        if !got.is_empty() {
            break got;
        }
        assert!(
            start.elapsed() < REPORT_DEADLINE,
            "age flush starved by a busy other series (quiet series' row never surfaced \
                 after {:?})",
            start.elapsed()
        );
        thread::sleep(Duration::from_millis(50));
    };
    assert_quotes_bit_eq(&[quiet], &got);

    busy_stop.store(true, Ordering::Relaxed);
    busy.join().unwrap();
    handle.shutdown();
}

/// The age-scan cadence rule, gated by arithmetic — no store, no writer thread, no sleeping.
///
/// [`age_flush_fires_under_busy_other_series`] above proves the rule end to end, but it can only
/// do so through a wall clock and five fsyncs. The rule itself is decidable without either, and
/// this is where it is decided.
mod age_scan_rule_tests {
    use super::*;

    /// The historical BROKEN cadence: the age scan ran ONLY in `recv_timeout`'s `Err(Timeout)`
    /// arm. Defined here, in the test, because it is the thing the real rule must disagree with.
    fn timeout_only_age_scan_due(
        since_last_scan: Duration,
        wait: Duration,
        recv_timed_out: bool,
    ) -> bool {
        recv_timed_out && since_last_scan >= wait
    }

    /// Walk one writer-loop's worth of iterations under a channel that NEVER goes quiet (every
    /// `recv` returns `Ok`, as it does whenever any of N multiplexed series is steadily active)
    /// and count how many age scans each rule would run. `rule` takes the same three facts, so
    /// both are driven by one checker over one scripted sequence.
    fn scans_over_a_busy_channel(rule: impl Fn(Duration, Duration, bool) -> bool) -> usize {
        let wait = Duration::from_millis(200);
        let mut since = Duration::ZERO;
        let mut scans = 0;
        // 1000 iterations at 10ms of simulated progress each = 10s of a channel that always has
        // a message ready — 50 `wait` periods' worth.
        for _ in 0..1000 {
            since += Duration::from_millis(10);
            if rule(since, wait, /* recv_timed_out */ false) {
                scans += 1;
                since = Duration::ZERO;
            }
        }
        scans
    }

    /// The negative control: one checker, pointed at the real rule and at the historical broken
    /// one, required to reach OPPOSITE verdicts. Without this, a rule that silently regained a
    /// `recv`-outcome dependency would still pass every timing-based test on a fast box.
    #[test]
    fn the_age_scan_rule_rejects_a_timeout_only_cadence() {
        let real = scans_over_a_busy_channel(|since, wait, _| age_scan_due(since, wait));
        let broken = scans_over_a_busy_channel(timeout_only_age_scan_due);

        assert_eq!(
            broken, 0,
            "the Timeout-only cadence must run ZERO age scans while the channel never goes \
                 quiet — that is the bug this rule replaced"
        );
        assert_eq!(
            real, 50,
            "the real rule must run one age scan per `wait` regardless of `recv`'s outcome \
                 (10s of simulated progress / 200ms wait)"
        );
    }

    /// The cadence is bounded ABOVE by `wait` too: a scan is due the moment `wait` has elapsed,
    /// never later, so a quiet series' exposure is `max_age + wait` and not a function of how
    /// much traffic the busy siblings pushed through in between.
    #[test]
    fn a_scan_is_due_exactly_once_wait_has_elapsed() {
        let wait = Duration::from_millis(200);
        assert!(!age_scan_due(Duration::from_millis(199), wait));
        assert!(age_scan_due(Duration::from_millis(200), wait));
        assert!(age_scan_due(Duration::from_secs(30), wait));
    }
}

#[test]
fn utc_rollover_splits_flushes() {
    let (dir, store) = open_store();
    // max_rows big enough that only the rollover (not row-count) drives the first flush.
    let config = RecorderConfig { max_rows: 1_000, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    let day0 = quote(1_000, 10.0); // 1970-01-01
    let day1 = quote(DAY + 1_000, 20.0); // 1970-01-02 — different UTC date -> rollover flush
    sink.quote(InstrumentKey::new(Venue::Polymarket, "TOK"), day0.clone());
    sink.quote(InstrumentKey::new(Venue::Polymarket, "TOK"), day1.clone());
    // Shutdown flushes the still-open day1 buffer; by the time it joins, the rollover flush of
    // day0 (triggered by day1 arriving) already ran — same ordered channel.
    handle.shutdown();

    let series = quote_series_dir(dir.path(), "polymarket", "TOK");
    assert_eq!(count_parquets(&series), 2, "one sealed part per UTC day (two commit keys)");
    assert!(series.join("date=1970-01-01").exists());
    assert!(series.join("date=1970-01-02").exists());

    let got = store
        .scan_quotes(SeriesOrigin::venue(Venue::Polymarket), "TOK", TimestampRange::all())
        .unwrap();
    assert_quotes_bit_eq(&[day0, day1], &got);
}

#[test]
fn shutdown_flushes_remainder() {
    let (_dir, store) = open_store();
    let config = RecorderConfig { max_rows: 1_000, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    let sent = vec![trade(1_000, 5.0), trade(1_500, 5.1)];
    for t in &sent {
        sink.trade(InstrumentKey::new(Venue::Polymarket, "TOK"), t.clone());
    }
    // Neither max_rows nor max_age has fired yet — only shutdown's flush-all makes this visible.
    handle.shutdown();

    let got = store
        .scan_trades(SeriesOrigin::venue(Venue::Polymarket), "TOK", TimestampRange::all())
        .unwrap();
    assert_trades_bit_eq(&sent, &got);
}

/// ⚠ **One producer, one series — so this test cannot see an attribution bug at all**, and for
/// a long time nothing else could either: it asserts `dropped() > 0`, which a counter covering
/// every series satisfies just as well as a keyed one. The two-producer twin
/// (`two_producers_overflow_and_the_quiet_series_is_named`) is where the key is gated; this one
/// stays as the "never blocks, never panics, still joins" case it was written for.
#[test]
fn overflow_drops_and_counts() {
    let (_dir, store) = open_store();
    let config = RecorderConfig { channel_cap: 1, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    // Flood far faster than the channel (capacity 1) can drain — some try_sends must fail.
    for i in 0..50_000i64 {
        sink.quote(InstrumentKey::new(Venue::Polymarket, "TOK"), quote(i, i as f64));
    }

    assert!(handle.dropped() > 0, "flooding a capacity-1 channel must drop rows, not block/panic");
    handle.shutdown(); // must still join cleanly — no deadlock from the overflow path
}

#[test]
fn book_is_noop() {
    let (dir, store) = open_store();
    let config = RecorderConfig::default();
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    let mut book = L2Book::new(0.01);
    book.apply_snapshot(1, &[L2BookLevel::new(10.0, 1.0)], &[L2BookLevel::new(10.5, 1.0)]);
    sink.book(InstrumentKey::new(Venue::Polymarket, "TOK"), Arc::new(book));
    handle.shutdown();

    // No book schema exists in the store at all — nothing was ever written for this series.
    assert!(!dir.path().join("kind=book").exists());
    let series = store.list_series().unwrap();
    assert!(series.is_empty(), "book() must not create any series");
}

fn book_upd(ts: i64, seq: u64, kind: L2BookUpdateKind) -> L2BookUpdate {
    L2BookUpdate {
        timestamp: ts,
        local_timestamp: ts + 1,
        sequence: seq,
        kind,
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(0.45, 10.0)],
        asks: vec![L2BookLevel::new(0.46, 5.0)],
        symbol: vike_marketdata::Symbol::default(),
    }
}

#[test]
fn book_updates_flush_and_roundtrip() {
    let (_dir, store) = open_store();
    let config = RecorderConfig { max_rows: 2, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();
    sink.book_update(
        InstrumentKey::new(Venue::Polymarket, "TOK"),
        book_upd(1_000, 1, L2BookUpdateKind::Snapshot),
    );
    sink.book_update(
        InstrumentKey::new(Venue::Polymarket, "TOK"),
        book_upd(1_005, 2, L2BookUpdateKind::Delta),
    );
    handle.shutdown();
    let got = store
        .scan_book_updates(SeriesOrigin::venue(Venue::Polymarket), "TOK", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].kind, L2BookUpdateKind::Snapshot);
    assert_eq!(got[1].sequence, 2);
    assert_eq!(got[0].bids[0].price.to_bits(), 0.45f64.to_bits());
}

#[test]
fn book_stream_status_recorded_as_markers() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    sink.book_update(
        InstrumentKey::new(Venue::Polymarket, "TOK"),
        book_upd(1_000, 1, L2BookUpdateKind::Snapshot),
    );
    sink.stream_status(
        "polymarket",
        "TOK",
        StreamWord::Lane(StreamLabel::Book),
        StreamStatus::GapStart { at_timestamp_ms: 2_000 },
    );
    sink.stream_status(
        "polymarket",
        "TOK",
        StreamWord::Lane(StreamLabel::Book),
        StreamStatus::Live { gap_started_timestamp_ms: Some(2_000) },
    );
    // A non-L2 lane still records nothing here (quotes/trades gap provenance = follow-up), and
    // it must not leak into the BOOK series either:
    sink.stream_status(
        "polymarket",
        "TOK",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamStatus::GapStart { at_timestamp_ms: 9_000 },
    );
    handle.shutdown();
    let got = store
        .scan_book_updates(SeriesOrigin::venue(Venue::Polymarket), "TOK", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), 3);
    assert_eq!(got[1].kind, L2BookUpdateKind::GapStart);
    assert_eq!(got[1].timestamp, 2_000);
    assert!(got[1].bids.is_empty() && got[1].asks.is_empty());
    assert_eq!(got[2].kind, L2BookUpdateKind::LiveResume);
}

/// **The DEPTH lane's markers land in the DEPTH series** — the disclosure half of the
/// forty-day binance perp reconnect loop.
///
/// `stream_status` early-returned for every stream but `"book"`, so `depth_main`'s `GapStart`
/// (one per reconnect cycle, ~20,000 a day on the broken lane) was written into no series at
/// all: a backtest reading `kind=depth` saw a book teleporting every 4.3 s with nothing to say
/// the live feed had been down between the rows.
///
/// Three assertions, each failing on a different way of reopening it: the markers are RECORDED,
/// they are recorded under `kind=depth` and NOT under `kind=book` (a marker in the wrong series
/// would corrupt the book lane's own chain and is the tempting one-line "fix"), and a non-L2
/// stream label still records nothing.
///
/// MUTATION PROOF: restore `if stream != "book" { return; }` and the depth scan comes back
/// empty on the two markers; route the `"depth"` arm to `Msg::Book` and the `kind=book`
/// assertion goes red.
#[test]
fn depth_stream_status_is_recorded_into_the_depth_series() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();

    sink.l2_snapshot(
        "binance",
        "BTCUSDT.P",
        0.1,
        vec![L2BookLevel::new(60000.0, 1.0)],
        vec![L2BookLevel::new(60001.0, 1.0)],
        1_000,
    );
    sink.stream_status(
        "binance",
        "BTCUSDT.P",
        StreamWord::Lane(StreamLabel::Depth),
        StreamStatus::GapStart { at_timestamp_ms: 2_000 },
    );
    sink.stream_status(
        "binance",
        "BTCUSDT.P",
        StreamWord::Lane(StreamLabel::Depth),
        StreamStatus::Live { gap_started_timestamp_ms: Some(2_000) },
    );
    // …and a lane with no L2BookUpdate series of its own is still dropped.
    sink.stream_status(
        "binance",
        "BTCUSDT.P",
        StreamWord::Lane(StreamLabel::Trades),
        StreamStatus::GapStart { at_timestamp_ms: 9_000 },
    );
    handle.shutdown();

    let got = store
        .scan_depth(SeriesOrigin::venue(Venue::Binance), "BTCUSDT.P", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), 3, "the snapshot plus BOTH depth markers: {got:?}");
    assert_eq!(got[1].kind, L2BookUpdateKind::GapStart);
    assert_eq!(got[1].timestamp, 2_000);
    assert!(got[1].bids.is_empty() && got[1].asks.is_empty(), "a marker carries no levels");
    assert_eq!(got[2].kind, L2BookUpdateKind::LiveResume);

    // No BOOK series exists at all — a depth marker written there would inject a `seq: 0` row
    // into a lane whose whole promise is a contiguous chain.
    let kinds: Vec<StoreKindId> =
        store.list_series().unwrap().into_iter().map(|s| s.kind).collect();
    assert_eq!(kinds, vec![StoreKindId::Depth], "depth markers must not create a book series");
}

/// **Every `StreamLabel` is DECIDED by the recorder, not just the two the tests above spell.**
/// Those tests pass the words `"book"`, `"depth"`, `"quotes"` and `"trades"` as literals, so a word
/// the vocabulary gained or respelled would stay green here while a lane's disclosures vanished.
/// This one walks `StreamLabel::ALL`: `where_the_marker_lands` is an exhaustive `match` (a new label
/// fails to compile it until somebody decides), and the store is asked what each label actually did.
#[test]
fn every_stream_label_lands_its_marker_where_the_recorder_decided() {
    /// Which series a label's `GapStart` marker is appended to, if any.
    enum Lands {
        Book,
        Depth,
        Nowhere,
    }
    fn where_the_marker_lands(label: StreamLabel) -> Lands {
        match label {
            StreamLabel::Book => Lands::Book,
            StreamLabel::Depth => Lands::Depth,
            StreamLabel::Quotes | StreamLabel::Trades => Lands::Nowhere,
        }
    }

    for label in StreamLabel::ALL {
        let (_dir, store) = open_store();
        let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
        // One data row in EACH L2 series first, so a marker that lands has a series to land in and
        // one that must not land is visible as a row count that did not move.
        sink.book_update(
            InstrumentKey::new(Venue::Binance, "S"),
            book_upd(1_000, 1, L2BookUpdateKind::Snapshot),
        );
        sink.l2_snapshot(
            "binance",
            "S",
            0.1,
            vec![L2BookLevel::new(1.0, 1.0)],
            vec![L2BookLevel::new(2.0, 1.0)],
            1_000,
        );
        sink.stream_status(
            "binance",
            "S",
            vike_model::StreamWord::Lane(label),
            StreamStatus::GapStart { at_timestamp_ms: 2_000 },
        );
        handle.shutdown();

        let book_rows = store
            .scan_book_updates(SeriesOrigin::venue(Venue::Binance), "S", TimestampRange::all())
            .unwrap()
            .len();
        let depth_rows = store
            .scan_depth(SeriesOrigin::venue(Venue::Binance), "S", TimestampRange::all())
            .unwrap()
            .len();
        let want = match where_the_marker_lands(label) {
            Lands::Book => (2, 1),
            Lands::Depth => (1, 2),
            Lands::Nowhere => (1, 1),
        };
        assert_eq!((book_rows, depth_rows), want, "{label:?}: (book rows, depth rows)");
    }
}

/// End-to-end producer -> writer-thread actor -> shutdown-flush -> store round-trip for the
/// equity lane (portfolio-observer PR-3, Task 3) — the same shape as the quote/trade lane
/// tests above, proving `record_equity` is wired through `Msg::Equity` / `ingest` (keyed by the
/// `EQUITY` [`RecKind`]) into `HistoryStore::append_equity`, keyed by `(venue, symbol)` exactly
/// like `HistoryStore::scan_equity` expects (`venue` = the namespace word, here `Venue::User`'s, since the
/// production `"portfolio"` is no origin the typed read can name; `symbol` = the per-exchange venue name
/// or the cross-venue `"TOTAL"` rollup).
#[test]
fn recorder_persists_equity_samples() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();

    let venue_sample = sample(1, 100.0, 0);
    let total_sample = sample(1, 250.0, 2);
    sink.record_equity("user", "binance", venue_sample.clone());
    sink.record_equity("user", "TOTAL", total_sample.clone());
    handle.shutdown(); // flushes + joins

    let got_venue = store
        .scan_equity(SeriesOrigin::venue(Venue::User), "binance", TimestampRange::all())
        .unwrap();
    let got_total = store
        .scan_equity(SeriesOrigin::venue(Venue::User), "TOTAL", TimestampRange::all())
        .unwrap();
    assert_eq!(got_venue.len(), 1);
    assert_eq!(got_total.len(), 1);

    // `venue` on the scanned row is re-injected from the `symbol` argument (see
    // `datafusion_hist/codec.rs`'s `batch_to_equities` — same shape as `kind=properties`), not
    // carried through from the row's own `.venue` field at append time.
    assert_eq!(got_venue[0].venue.to_string(), "binance");
    assert_eq!(got_total[0].venue, vike_model::EquitySeries::Total);

    assert_eq!(got_venue[0].timestamp, venue_sample.timestamp);
    assert_eq!(got_venue[0].equity.to_bits(), venue_sample.equity.to_bits());
    assert_eq!(got_venue[0].realized.to_bits(), venue_sample.realized.to_bits());
    assert_eq!(got_venue[0].unrealized.to_bits(), venue_sample.unrealized.to_bits());
    assert_eq!(got_venue[0].missing_prices, venue_sample.missing_prices);

    assert_eq!(got_total[0].equity.to_bits(), total_sample.equity.to_bits());
    assert_eq!(got_total[0].missing_prices, total_sample.missing_prices);
}

#[test]
fn equity_shutdown_flushes_remainder() {
    // Mirrors `shutdown_flushes_remainder` for quotes/trades: neither max_rows nor max_age
    // has fired — only shutdown's flush-all makes the buffered equity rows visible.
    let (_dir, store) = open_store();
    let config = RecorderConfig { max_rows: 1_000, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    let sent = vec![sample(1_000, 10.0, 0), sample(1_500, 11.0, 0)];
    for s in &sent {
        sink.record_equity("user", "binance", s.clone());
    }
    handle.shutdown();

    let got = store
        .scan_equity(SeriesOrigin::venue(Venue::User), "binance", TimestampRange::all())
        .unwrap();
    assert_eq!(got.len(), sent.len());
    for (want, got) in sent.iter().zip(&got) {
        assert_eq!(want.timestamp, got.timestamp);
        assert_eq!(want.equity.to_bits(), got.equity.to_bits());
    }
}

#[test]
fn equity_overflow_drops_and_counts() {
    // Mirrors `overflow_drops_and_counts`: flooding a capacity-1 channel must drop rows (via
    // the shared `send` helper's dropped-counter path), never block or panic the caller.
    let (_dir, store) = open_store();
    let config = RecorderConfig { channel_cap: 1, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    for i in 0..50_000i64 {
        sink.record_equity("user", "binance", sample(i, i as f64, 0));
    }

    assert!(
        handle.dropped() > 0,
        "flooding a capacity-1 channel must drop equity rows, not block/panic"
    );
    handle.shutdown(); // must still join cleanly — no deadlock from the overflow path
}

const HOLE_FROM: i64 = 86_400_000 + 5_000;

fn holes_lane() -> SeriesId {
    SeriesId::per_symbol(StoreKindId::Quote, SeriesOrigin::venue(Venue::Ctrader), "EURUSD", None)
        .with_source(vike_data::store::store_kind::QUOTE_HOLES_LANE)
}

fn hole_rows(store: &HistoryStoreDataFusion) -> Vec<(i64, i64)> {
    hole_rows_of(store, Venue::Ctrader, "EURUSD")
}

fn hole_rows_of(store: &HistoryStoreDataFusion, venue: Venue, symbol: &str) -> Vec<(i64, i64)> {
    store
        .scan_quotes_sourced_capped(
            SeriesOrigin::venue(venue),
            vike_data::store::store_kind::QUOTE_HOLES_LANE,
            symbol,
            TimestampRange::all(),
            None,
        )
        .unwrap()
        .iter()
        .map(|q| (q.timestamp, q.local_timestamp))
        .collect()
}

/// **A hole survives the recorder's restart, open and closed.** The open mark is on disk when the
/// recorder stops mid-outage; a later recorder's close sits beside it. Saying a mark twice stores it once.
#[test]
fn a_tape_hole_is_marked_open_then_closed_across_a_recorder_restart() {
    let dir = tempfile::tempdir().unwrap();
    let open =
        |dir: &tempfile::TempDir| Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let word = vike_model::StreamWord::TapeHole;

    let (sink, handle) = RecorderSink::spawn(open(&dir), RecorderConfig::default()).unwrap();
    let gap = StreamStatus::GapStart { at_timestamp_ms: HOLE_FROM };
    sink.stream_status("ctrader", "EURUSD", word, gap);
    sink.stream_status("ctrader", "EURUSD", word, gap);
    handle.shutdown();
    assert_eq!(hole_rows(&open(&dir)), [(HOLE_FROM, 0)], "the open mark outlives the recorder");

    let before = vike_model::now_ms();
    let (sink, handle) = RecorderSink::spawn(open(&dir), RecorderConfig::default()).unwrap();
    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(HOLE_FROM) };
    sink.stream_status("ctrader", "EURUSD", word, live);
    handle.shutdown();

    let rows = hole_rows(&open(&dir));
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows.iter().all(|(from, _)| *from == HOLE_FROM), "{rows:?}");
    let closed = rows.iter().map(|(_, to)| *to).max().unwrap();
    assert!(closed >= before, "the close stamps the recorder's clock: {rows:?}");
}

/// **A mark changes no read that does not name its lane, and no count of the tape.** The tape's scan, the
/// inventory, the coverage report and the tape's liveness are what they were without it; only
/// `list_series`, which is the whole tree, shows the lane.
#[test]
fn a_tape_hole_changes_no_default_read_and_no_liveness_of_the_tape() {
    let word = vike_model::StreamWord::TapeHole;
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    sink.quote(InstrumentKey::new(Venue::Ctrader, "EURUSD"), quote(HOLE_FROM - 1, 1.1));
    sink.stream_status(
        "ctrader",
        "EURUSD",
        word,
        StreamStatus::GapStart { at_timestamp_ms: HOLE_FROM },
    );
    sink.quote(InstrumentKey::new(Venue::Ctrader, "EURUSD"), quote(HOLE_FROM + 1, 1.2));
    sink.stream_status(
        "ctrader",
        "EURUSD",
        word,
        StreamStatus::Live { gap_started_timestamp_ms: Some(HOLE_FROM) },
    );
    sink.stream_status(
        "ctrader",
        "EURUSD",
        word,
        StreamStatus::Live { gap_started_timestamp_ms: None },
    );
    let status = StreamStatus::Stale { newest_data_timestamp_ms: HOLE_FROM, now_ms: HOLE_FROM + 7 };
    sink.stream_status("ctrader", "EURUSD", word, status);
    let live = {
        // The two quotes reached the writer once the marks behind them have been written, or never.
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while hole_rows(&store).len() < 2 && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        handle.liveness()
    };
    handle.shutdown();

    assert_eq!(live["quote/ctrader/EURUSD"].rows, 2, "a mark is no row of the tape: {live:?}");
    assert_eq!(live.len(), 1, "and no series of its own there: {live:?}");
    assert_eq!(
        hole_rows(&store).len(),
        2,
        "a `Live` that closes nothing and a `Stale` mark nothing"
    );

    let tape = store
        .scan_quotes(SeriesOrigin::venue(Venue::Ctrader), "EURUSD", TimestampRange::all())
        .unwrap();
    assert_eq!(
        tape.iter().map(|q| q.timestamp).collect::<Vec<_>>(),
        [HOLE_FROM - 1, HOLE_FROM + 1]
    );
    let tape_id = SeriesId::per_symbol(
        StoreKindId::Quote,
        SeriesOrigin::venue(Venue::Ctrader),
        "EURUSD",
        None,
    );
    let inventory = store.inventory().unwrap();
    assert_eq!(inventory.len(), 1, "the inventory answers for what a read can read: {inventory:?}");
    assert_eq!((&inventory[0].0, inventory[0].1.rows), (&tape_id, 2));
    assert_eq!(store.coverage_report().unwrap().len(), 1);
    let mut listed = store.list_series().unwrap();
    listed.sort();
    assert_eq!(listed, [tape_id, holes_lane()]);
    let keys = store.series_commits(&holes_lane()).unwrap();
    assert!(keys.iter().all(|k| k.starts_with("quote-hole-ctrader-EURUSD-")), "{keys:?}");
}

/// **A TOP lane's outage writes ONE quote hole into its quote series' hole lane** (decision 0193). An engine venue's
/// top-of-book lane says its outage on `quotes` and as `tape-hole`, a `GapStart` then a `Live` on each
/// (`crates/vike-bridge-core/src/data_client/bus/client_tests.rs`'s `a_top_lanes_outage_is_one_tape_hole_and_a_clean_run_none`):
/// the recorder stores the open mark and its close in binance's quote hole lane, and the `quotes` words mark nothing.
#[test]
fn a_top_lanes_outage_writes_one_quote_hole_into_the_quote_series_lane() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    let before = vike_model::now_ms();
    let gap = StreamStatus::GapStart { at_timestamp_ms: HOLE_FROM };
    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(HOLE_FROM) };
    for status in [gap, live] {
        for word in [StreamWord::Lane(StreamLabel::Quotes), StreamWord::TapeHole] {
            sink.stream_status("binance", "BTCUSDT", word, status);
        }
    }
    handle.shutdown();

    let rows = hole_rows_of(&store, Venue::Binance, "BTCUSDT");
    assert_eq!(rows.len(), 2, "one open mark and one close: {rows:?}");
    assert!(rows.contains(&(HOLE_FROM, 0)), "the open mark: {rows:?}");
    assert!(
        rows.iter().any(|&(from, to)| from == HOLE_FROM && to >= before),
        "the close: {rows:?}"
    );
    let holes = SeriesId::per_symbol(
        StoreKindId::Quote,
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        None,
    )
    .with_source(vike_data::store::store_kind::QUOTE_HOLES_LANE);
    assert_eq!(
        store.list_series().unwrap(),
        [holes],
        "the `quotes` words write no series of their own"
    );
}

/// **A venue that does not say the word leaves what it always left**: a `quotes` disclosure marks nothing,
/// on the tape or in the lane.
#[test]
fn a_quotes_disclosure_still_marks_nothing() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote(1_000, 1.1));
    sink.stream_status(
        "oanda",
        "EURUSD",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamStatus::GapStart { at_timestamp_ms: 2_000 },
    );
    handle.shutdown();
    assert_eq!(
        store.list_series().unwrap(),
        [SeriesId::per_symbol(
            StoreKindId::Quote,
            SeriesOrigin::venue(Venue::Oanda),
            "EURUSD",
            None
        )]
    );
}

/// A mark the channel could not take is charged to the lane, so a loss report names the hole's series.
#[test]
fn a_tape_hole_the_channel_refused_is_counted_against_its_lane() {
    let msg =
        Msg::QuoteHole { key: InstrumentKey::new(Venue::Ctrader, "EURUSD"), from_ms: 1, to_ms: 0 };
    assert_eq!(msg.into_series_id(), Some(holes_lane()));
}

/// **The venue `source_of` names is written to its lane, under the recorder's own key, even with a group
/// resolver that claims it; every other venue to its own leaf; and no read of the symbol sees the lane.**
#[test]
fn a_venue_with_a_lane_is_recorded_into_it_and_another_venue_as_ever() {
    fn lane_of(venue: &str) -> Option<&'static str> {
        (venue == "dukascopy").then_some("recorder")
    }
    let (_dir, store) = open_store();
    let config = RecorderConfig {
        source_of: Some(lane_of),
        grouping: Some(Arc::new(|venue: &str, _: &str| {
            (venue == "dukascopy").then(|| "family".to_string())
        })),
        ..RecorderConfig::default()
    };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();

    sink.quote(InstrumentKey::new(Venue::Dukascopy, "EURUSD"), quote(1_000, 1.1));
    sink.quote(InstrumentKey::new(Venue::Dukascopy, "EURUSD"), quote(2_000, 1.2));
    sink.quote(InstrumentKey::new(Venue::Oanda, "EURUSD"), quote(1_000, 1.3));
    handle.shutdown();

    let lane = SeriesId::per_symbol(
        StoreKindId::Quote,
        SeriesOrigin::venue(Venue::Dukascopy),
        "EURUSD",
        None,
    )
    .with_source("recorder");
    let other =
        SeriesId::per_symbol(StoreKindId::Quote, SeriesOrigin::venue(Venue::Oanda), "EURUSD", None);
    let mut listed = store.list_series().unwrap();
    listed.sort();
    assert_eq!(listed, [lane.clone(), other]);
    assert_eq!(store.series_coverage(&lane).unwrap().rows, 2);
    let keys = store.series_commits(&lane).unwrap();
    assert!(keys.iter().all(|k| k.starts_with("live-dukascopy-EURUSD-quote-")), "{keys:?}");
    assert!(
        store
            .scan_quotes(SeriesOrigin::venue(Venue::Dukascopy), "EURUSD", TimestampRange::all())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .scan_quotes(SeriesOrigin::venue(Venue::Oanda), "EURUSD", TimestampRange::all())
            .unwrap()
            .len(),
        1
    );
}

/// Binance's `BTCUSDT.P` series of `interval`.
fn btc(interval: &str) -> SeriesKey {
    SeriesKey::from_words("binance", "BTCUSDT.P", interval).expect("a series")
}

/// Binance's own USDⓈ-M BTCUSDT 1m candles of 2025-06-01 00:00 and 00:01, as published (measured
/// 2026-11-16 from `data.binance.vision`): what a live close of those minutes carries.
fn binance_close(minute: i64) -> Bar {
    let (open, high, low, close, volume) = match minute {
        0 => (104_544.6, 104_599.6, 104_544.6, 104_599.5, 72.711),
        _ => (104_599.5, 104_599.6, 104_536.3, 104_554.5, 64.235),
    };
    Bar {
        timestamp: 1_748_736_000_000 + minute * 60_000,
        open,
        high,
        low,
        close,
        volume,
        symbol: None,
    }
}

/// **A closed live bar lands in the recorder's lane and nowhere else** (`flags.record_bars`, on by
/// default since the owner's ruling of 2026-11-17): a read that names the lane gets it bit for bit, the
/// venue's sourceless candles (what a chart, a backtest and a strategy's start history read) stay empty,
/// a close said twice is stored once, and a missed close stays a hole: nothing is invented for it.
#[test]
fn a_closed_live_bar_is_recorded_into_the_recorders_lane_and_never_the_candles() {
    let (_dir, store) = open_store();
    let config = RecorderConfig { record_bars: true, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();
    sink.close_bar(btc("1m"), binance_close(0));
    sink.close_bar(btc("1m"), binance_close(0));
    sink.close_bar(btc("1m"), binance_close(3)); // minutes 1 and 2 never arrived
    sink.seed_bars(btc("1m"), vec![binance_close(1)]); // a REST seed: not recorded
    sink.forming_bar(btc("1m"), binance_close(4)); // not closed: not recorded
    handle.shutdown();

    let lane = store
        .load_bars_sourced_capped(
            SeriesOrigin::venue(Venue::Binance),
            RECORDER_LANE,
            "BTCUSDT.P",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
            None,
        )
        .unwrap();
    let want = [binance_close(0), binance_close(3)];
    assert_eq!(lane.len(), 2, "one row per close, the hole kept: {lane:?}");
    for (got, want) in lane.iter().zip(&want) {
        assert_eq!(got.timestamp, want.timestamp);
        for (g, w) in [
            (got.open, want.open),
            (got.high, want.high),
            (got.low, want.low),
            (got.close, want.close),
            (got.volume, want.volume),
        ] {
            assert_eq!(g.to_bits(), w.to_bits(), "{got:?}");
        }
    }
    assert!(
        store
            .load_bars(
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT.P",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all()
            )
            .unwrap()
            .is_empty(),
        "the venue's candles are untouched"
    );
    let id = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT.P",
        BarInterval::from_word("1m"),
    )
    .with_source(RECORDER_LANE);
    assert_eq!(store.list_series().unwrap(), std::slice::from_ref(&id));
    // One flush (the shutdown's), so ONE key, in the tick tapes' shape with the kind tag `bar`.
    let keys = store.series_commits(&id).unwrap();
    assert_eq!(keys.len(), 1, "{keys:?}");
    assert!(
        keys[0].starts_with("live-binance-BTCUSDT.P/1m-bar-1748736000000-1748736180000-"),
        "{keys:?}"
    );
}

/// **REVIEW-LIVE-MONEY H1: below its write floor the recorder writes NOTHING and counts what it discarded**;
/// once the floor answers room again the next flush is written as ever. The floor is a fake here (a flag);
/// the datahub hands its live-bar recorder `vike_boot::disk_floor`'s free-space check.
#[test]
fn below_the_write_floor_a_flush_is_discarded_and_counted_and_room_writes_again() {
    use std::sync::atomic::AtomicBool;
    let (_dir, store) = open_store();
    let full = Arc::new(AtomicBool::new(true));
    let floor_says = Arc::clone(&full);
    let config = RecorderConfig {
        record_bars: true,
        max_rows: 1,
        write_floor: Some(Arc::new(move || {
            floor_says.load(Ordering::SeqCst).then(|| "the disk is below its floor".to_string())
        })),
        ..RecorderConfig::default()
    };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();
    let lane = || {
        store
            .load_bars_sourced_capped(
                SeriesOrigin::venue(Venue::Binance),
                RECORDER_LANE,
                "BTCUSDT.P",
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                TimestampRange::all(),
                None,
            )
            .unwrap()
    };
    sink.close_bar(btc("1m"), binance_close(0));
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    while handle.discarded() < 1 && Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(handle.discarded(), 1, "the close flushed into the floor and was counted");
    assert!(lane().is_empty(), "nothing was written below the floor");

    full.store(false, Ordering::SeqCst);
    sink.close_bar(btc("1m"), binance_close(1));
    handle.shutdown();
    let written = lane();
    assert_eq!(written.len(), 1, "room again: the next close is written: {written:?}");
    assert_eq!(written[0].timestamp, binance_close(1).timestamp);
}

/// **A replayed close adds no row, in the open buffer or after its flush**, by the live core's rule: the
/// same close again, or one older than the last taken, is dropped; a close of the same time with other
/// values is taken and a read answers the newest. A flush every two closes (`max_rows`, the tape's rule).
#[test]
fn a_replayed_close_adds_no_row_before_or_after_its_flush() {
    let (_dir, store) = open_store();
    let config = RecorderConfig { record_bars: true, max_rows: 2, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();
    let send = |minute: i64| sink.close_bar(btc("1m"), binance_close(minute));
    send(0);
    send(1); // the buffer holds two: flush one
    send(1); // the same close again, after its flush
    send(0); // an older close
    send(2);
    send(2); // the same close again, in the open buffer
    let revised = Bar { close: 104_560.0, ..binance_close(2) };
    sink.close_bar(btc("1m"), revised.clone()); // the same time, other values
    handle.shutdown();

    let id = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT.P",
        BarInterval::from_word("1m"),
    )
    .with_source(RECORDER_LANE);
    let read = store
        .load_bars_sourced_capped(
            SeriesOrigin::venue(Venue::Binance),
            RECORDER_LANE,
            "BTCUSDT.P",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            TimestampRange::all(),
            None,
        )
        .unwrap();
    assert_eq!(
        read.iter().map(|b| b.timestamp).collect::<Vec<_>>(),
        [0, 1, 2].map(|m| 1_748_736_000_000 + m * 60_000)
    );
    assert_eq!(read[2].close.to_bits(), revised.close.to_bits(), "the newest close of a time");
    assert_eq!(store.series_coverage(&id).unwrap().rows, 4, "three closes and the revision");
    assert_eq!(store.series_commits(&id).unwrap().len(), 2, "two flushes, two keys");
}

/// **A recorder spawned without `record_bars` stores no bar, whatever it is handed**: the tick recorder,
/// and the live-bar recorder of a `flags.record_bars = false` box (which is never spawned at all), are
/// exactly what they were.
#[test]
fn a_recorder_without_record_bars_stores_no_close() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    sink.close_bar(btc("1m"), binance_close(0));
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote(1_748_736_000_000, 1.0));
    handle.shutdown();
    assert_eq!(
        store.list_series().unwrap(),
        [SeriesId::per_symbol(
            StoreKindId::Quote,
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT.P",
            None
        )]
    );
}

/// A close the channel could not take is charged to the recorder's bar lane, interval and all.
#[test]
fn a_closed_bar_the_channel_refused_is_counted_against_its_lane() {
    let msg = Msg::Bar { key: btc("1m"), bar: binance_close(0) };
    let lane = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT.P",
        BarInterval::from_word("1m"),
    )
    .with_source(RECORDER_LANE);
    assert_eq!(msg.into_series_id(), Some(lane));
}

/// **A long recording spends one commit key per FLUSH, not per bar; the `bar@recorder` retention bounds
/// them; a replayed close adds nothing.** Ten days of hourly closes, each day one recorder run under the
/// tape's default flush rules (one flush, at its stop) and one maintenance pass keeping the last three days
/// (`config.recorder_retention_days_by_kind`'s `bar@recorder`, the `(Bar, Some("recorder"))` entry here): a day
/// of 24 bars is ONE key, the key set never passes three, a close said again in the run adds no row and no
/// key, one said again by a LATER run is still read once, and the venue's sourceless candles of the same
/// symbol keep every bar (a lane word reaches its lane only). A key lives exactly as long as its part
/// (`datafusion_hist/manifest.rs`'s module doc), which is why retention is its bound.
#[test]
fn a_long_recording_keeps_its_keys_to_the_lane_retention_and_still_dedupes_a_replayed_close() {
    use crate::hist_maint::{MaintenanceConfig, RetentionPolicy};

    const HOUR: i64 = 3_600_000;
    let close = |at: i64| Bar { timestamp: at, ..binance_close(0) };
    let (_dir, store) = open_store();
    let candles: Vec<Bar> = (0..240).map(|h| close(1_748_736_000_000 + h * HOUR)).collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT.P",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &candles,
            Some("candles"),
        )
        .unwrap();
    let lane = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT.P",
        BarInterval::from_word("1h"),
    )
    .with_source(RECORDER_LANE);
    let recording = RecorderConfig { record_bars: true, ..RecorderConfig::default() };
    let record = |bars: &[Bar]| {
        let (sink, handle) = RecorderSink::spawn(store.clone(), recording.clone()).unwrap();
        for bar in bars {
            sink.close_bar(btc("1h"), bar.clone());
        }
        handle.shutdown();
    };

    for day in 0..10_i64 {
        let mut closes = candles[(day * 24) as usize..((day + 1) * 24) as usize].to_vec();
        closes.push(closes[23].clone()); // the day's last close, said again in the same run
        record(&closes);
        let keep_from = 1_748_736_000_000 + (day - 2) * DAY;
        let config = MaintenanceConfig {
            retention_by_kind: [(
                (StoreKindId::Bar, Some(RECORDER_LANE.to_string())),
                RetentionPolicy { before_timestamp: Some(keep_from), max_age_ms: None },
            )]
            .into(),
            ..MaintenanceConfig::default()
        };
        store.run_maintenance(&config).unwrap();
        let keys = store.series_commits(&lane).unwrap().len();
        assert_eq!(keys, day.min(2) as usize + 1, "day {day}: one key a day, three days at most");
        let stored = store.series_coverage(&lane).unwrap().rows;
        assert_eq!(stored, (day.min(2) as u64 + 1) * 24, "day {day}: the replay added no row");
    }

    let rows = |s: &HistoryStoreDataFusion| {
        s.load_bars_sourced_capped(
            SeriesOrigin::venue(Venue::Binance),
            RECORDER_LANE,
            "BTCUSDT.P",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            TimestampRange::all(),
            None,
        )
        .unwrap()
        .len()
    };
    assert_eq!(rows(&store), 72);
    // A later run holds no memory of the last: its replay is one more stored row, under one more key,
    // and a read (like a compaction) keeps one bar per time.
    record(&candles[239..]);
    assert_eq!(rows(&store), 72, "a replay by a later run is still read once");
    let kept = store
        .load_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT.P",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            TimestampRange::all(),
        )
        .unwrap();
    assert_eq!(kept.len(), 240, "the venue's candles are not the lane's to prune");
}

/// **The bar buffers honour the age they are given, the same `max_age` the tape's buffers use.** An hour
/// (the datahub's default for recorded bars) holds an hour of 1m closes, sixty, in ONE flush; a short age
/// flushes each close on its own while the recorder runs.
#[test]
fn the_bar_buffers_flush_at_the_age_they_are_given() {
    let lane = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT.P",
        BarInterval::from_word("1m"),
    )
    .with_source(RECORDER_LANE);
    let minute = |m: i64| Bar { timestamp: 1_748_736_000_000 + m * 60_000, ..binance_close(0) };
    let spawn = |store: &Arc<HistoryStoreDataFusion>, max_age: std::time::Duration| {
        let config = RecorderConfig { record_bars: true, max_age, ..RecorderConfig::default() };
        RecorderSink::spawn(store.clone(), config).unwrap()
    };

    let (_dir, store) = open_store();
    let (sink, handle) = spawn(&store, std::time::Duration::from_secs(3_600));
    for m in 0..60 {
        sink.close_bar(btc("1m"), minute(m));
    }
    handle.shutdown();
    assert_eq!(store.series_commits(&lane).unwrap().len(), 1, "sixty closes, one flush");
    assert_eq!(store.series_coverage(&lane).unwrap().rows, 60);

    let (_dir, store) = open_store();
    let (sink, handle) = spawn(&store, std::time::Duration::from_millis(20));
    let flushed = |n: usize| {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while store.series_commits(&lane).map_or(0, |k| k.len()) < n && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        store.series_commits(&lane).unwrap().len()
    };
    sink.close_bar(btc("1m"), minute(0));
    assert_eq!(flushed(1), 1, "the close flushed by age while the recorder runs");
    sink.close_bar(btc("1m"), minute(1));
    assert_eq!(flushed(2), 2, "and the next one in a flush of its own");
    handle.shutdown();
}

/// **The arrival records forget a series silent past the cutoff** (`LiveCells::forget_before`, the writer's
/// `LIVENESS_FORGET_AFTER_MS`): a rotated token's record no longer stays for the process's life, and a series
/// still arriving keeps its count.
#[test]
fn the_arrival_records_forget_a_series_silent_past_the_cutoff() {
    let cells = LiveCells::default();
    let key = |symbol: &str| InstrumentKey::new(Venue::Polymarket, symbol);
    cells.arrived(StoreKindId::Book, key("ROTATED"), 1_000);
    cells.arrived(StoreKindId::Book, key("LIVE"), 5_000);
    cells.arrived(StoreKindId::Book, key("LIVE"), 6_000);
    cells.forget_before(2_000);
    assert_eq!(
        cells.snapshot(),
        [((StoreKindId::Book, key("LIVE")), Liveness { rows: 2, last_ms: 6_000 })]
    );
}
