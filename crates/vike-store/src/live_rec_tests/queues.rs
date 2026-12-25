//! The writer queues by kind (`live_rec.rs`'s `Queue`): a book writer held on its series' lock delays no
//! other kind, a held lock keeps its batch until the lock frees, the stop flushes every queue without
//! waiting out a lock, and each series keeps its arrival order through its queue.

use super::*;
use std::fs::File;
use std::path::{Path, PathBuf};
use vike_marketdata::L2BookLevel;

/// Longer than one of the store's lock spins (2,000 × 2 ms, ~4 s: `SeriesLock::acquire`) by half again, so
/// a writer's first try on a lock held this long has failed and a recorder that discarded on that failure
/// would have counted its batch lost by now.
const PAST_ONE_SPIN: Duration = Duration::from_secs(6);

fn book_row(ts: i64, seq: u64) -> L2BookUpdate {
    L2BookUpdate {
        timestamp: ts,
        local_timestamp: 0,
        sequence: seq,
        kind: L2BookUpdateKind::Delta,
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(0.40, 10.0)],
        asks: vec![L2BookLevel::new(0.41, 12.0)],
        symbol: Default::default(),
    }
}

fn equity(ts: i64) -> EquitySample {
    EquitySample {
        timestamp: ts,
        venue: vike_model::EquitySeries::Total,
        equity: 100.0,
        realized: 0.0,
        unrealized: 0.0,
        missing_prices: 0,
    }
}

fn polymarket(symbol: &str) -> InstrumentKey {
    InstrumentKey::new(Venue::Polymarket, symbol)
}

fn binance(symbol: &str) -> InstrumentKey {
    InstrumentKey::new(Venue::Binance, symbol)
}

fn books(store: &HistoryStoreDataFusion, symbol: &str) -> Vec<L2BookUpdate> {
    store
        .scan_book_updates(SeriesOrigin::venue(Venue::Polymarket), symbol, TimestampRange::all())
        .unwrap()
}

/// The leaf the store keeps `symbol`'s series in, found on disk: the symbol is spelled by no other series
/// of a test.
fn leaf_of(root: &Path, symbol: &str) -> PathBuf {
    let want = format!("symbol={symbol}");
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n == want.as_str()) {
                    return path;
                }
                dirs.push(path);
            }
        }
    }
    panic!("no leaf of {symbol} under {}", root.display());
}

/// Hold the polymarket book series `symbol`'s lock, as a compaction's plan or publish does: the series is
/// made first (one row at ts 1, written straight to the store), so its leaf and lock file exist.
fn hold_book_lock(root: &Path, store: &HistoryStoreDataFusion, symbol: &str) -> File {
    let origin = SeriesOrigin::venue(Venue::Polymarket);
    store.append_book_updates(origin, symbol, &[book_row(1, 1)], Some("seed")).unwrap();
    let lock = leaf_of(root, symbol).join("_manifest.lock");
    let file = std::fs::OpenOptions::new().write(true).open(lock).unwrap();
    file.try_lock().expect("the test must hold the series lock for this to prove anything");
    file
}

/// Poll `what` until it answers, at most [`REPORT_DEADLINE`].
fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(got) = ready() {
            return got;
        }
        assert!(started.elapsed() < REPORT_DEADLINE, "{what}: not after {:?}", started.elapsed());
        thread::sleep(Duration::from_millis(20));
    }
}

/// Wait until `n` rows of `kind`'s `venue`/`symbol` series reached its writer: the last one's `ingest` is
/// where a `max_rows` flush starts.
fn wait_arrived(handle: &RecorderHandle, kind: StoreKindId, venue: &str, symbol: &str, n: u64) {
    let key = series_key(kind, venue, symbol);
    wait_for(&format!("{n} rows of {key} at the writer"), || {
        handle.liveness().get(&key).is_some_and(|l| l.rows == n).then_some(())
    });
}

/// **The owner's case (2026-12-18): a book writer held on its series' lock while trades keep arriving.**
/// Every trade is written, none dropped, while the book batch still waits on the lock: the trade queue has
/// its own writer. With one writer for every kind the trades would sit behind the book's lock wait (up to
/// the 30 s retry window, past this test's deadline) and, past the queue's capacity, be dropped.
#[test]
fn a_book_writer_held_on_its_lock_delays_no_trade() {
    let (dir, store) = open_store();
    // Both kinds flush by `max_rows` alone (300 trades are three flushes): an age flush could start the
    // book's before its hundredth row arrived. Three flushes prove the trade writer runs while the book's
    // waits; more only add parts every poll's scan rereads (2,000 missed the deadline on a busy lane).
    let config = RecorderConfig { max_rows: 100, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();
    let held = hold_book_lock(dir.path(), &store, "HELD");

    for i in 0..100 {
        sink.book_update(polymarket("HELD"), book_row(1_000 + i, 2 + i as u64));
    }
    // The hundredth row's `ingest` starts the flush, on the book writer, against the held lock.
    wait_arrived(&handle, StoreKindId::Book, "polymarket", "HELD", 100);

    let sent: Vec<TickTrade> = (0..300).map(|i| trade(1_000 + i, 50_000.0 + i as f64)).collect();
    for t in &sent {
        sink.trade(binance("BTCUSDT"), t.clone());
    }
    let got = wait_for("every trade written while the book's lock is held", || {
        let got = store
            .scan_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", TimestampRange::all())
            .unwrap();
        (got.len() == sent.len()).then_some(got)
    });
    assert!(got.iter().zip(&sent).all(|(g, s)| g.price.to_bits() == s.price.to_bits()));
    assert_eq!(handle.dropped(), 0, "no row of any kind was dropped");
    assert_eq!(handle.discarded(), 0, "the book batch is kept, not discarded");
    assert_eq!(books(&store, "HELD").len(), 1, "the book batch is still waiting: only the seed");

    drop(held);
    handle.shutdown();
}

/// **A held series lock KEEPS the batch, and writes it once the lock frees** (`append_with_retry`'s slow
/// path): held past one of the store's spins, the batch is not discarded; let go, it is written by a
/// retry before any stop, with no row lost. Until the queues split, that try was the only one and the
/// batch was discarded (the CI box, 2026-12-18: 5,000 book rows on a lock its compaction held).
#[test]
fn a_held_lock_keeps_the_batch_and_writes_it_when_the_lock_frees() {
    let (dir, store) = open_store();
    let config = RecorderConfig { max_rows: 100, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();
    let held = hold_book_lock(dir.path(), &store, "HELD");

    for i in 0..100 {
        sink.book_update(polymarket("HELD"), book_row(1_000 + i, 2 + i as u64));
    }
    // The flush has begun; past one spin its first try has failed on the held lock.
    wait_arrived(&handle, StoreKindId::Book, "polymarket", "HELD", 100);
    thread::sleep(PAST_ONE_SPIN);
    assert_eq!(handle.discarded(), 0, "a try failed on the held lock, and the batch was kept");
    assert_eq!(books(&store, "HELD").len(), 1, "nothing is written while the lock is held");

    drop(held);
    let written = wait_for("the kept batch written after the lock freed", || {
        let got = books(&store, "HELD");
        (got.len() == 101).then_some(got)
    });
    let seqs: Vec<u64> = written.iter().map(|u| u.sequence).collect();
    assert_eq!(seqs, (1..=101).collect::<Vec<_>>(), "the seed, then the batch, whole");
    assert_eq!(handle.lost(), 0, "no row lost, dropped or discarded");
    handle.shutdown();
}

/// **Each series keeps its arrival order through its queue.** Four kinds interleaved row by row, flushed
/// every 7 rows; every row of a quote or trade series carries ONE millisecond, so the store's read hands
/// them back in the order their parts were committed and, inside a part, written: the order the writer took
/// them in, which must be the order they were sent.
#[test]
fn each_series_keeps_its_arrival_order_through_its_queue() {
    let (_dir, store) = open_store();
    let config = RecorderConfig { max_rows: 7, ..RecorderConfig::default() };
    let (sink, handle) = RecorderSink::spawn(store.clone(), config).unwrap();
    let n = 60;
    for i in 0..n {
        sink.quote(polymarket("A"), quote(5_000, i as f64));
        sink.book_update(polymarket("K"), book_row(5_000 + i, 1 + i as u64));
        sink.trade(binance("T"), trade(5_000, 100.0 + i as f64));
        sink.quote(polymarket("B"), quote(5_000, 1_000.0 + i as f64));
        sink.l2_snapshot("binance", "D", 0.5, vec![L2BookLevel::new(1.0, 1.0)], Vec::new(), 5_000);
    }
    handle.shutdown();

    let bids = |symbol: &str| -> Vec<f64> {
        let origin = SeriesOrigin::venue(Venue::Polymarket);
        let rows = store.scan_quotes(origin, symbol, TimestampRange::all()).unwrap();
        rows.iter().map(|q| q.bid).collect()
    };
    assert_eq!(bids("A"), (0..n).map(|i| i as f64).collect::<Vec<_>>(), "quote A, in order");
    assert_eq!(bids("B"), (0..n).map(|i| 1_000.0 + i as f64).collect::<Vec<_>>(), "quote B");
    let prices: Vec<f64> = store
        .scan_trades(SeriesOrigin::venue(Venue::Binance), "T", TimestampRange::all())
        .unwrap()
        .iter()
        .map(|t| t.price)
        .collect();
    assert_eq!(prices, (0..n).map(|i| 100.0 + i as f64).collect::<Vec<_>>(), "trade T");
    assert_eq!(books(&store, "K").len(), n as usize, "book K, every row");
    let depth =
        store.scan_depth(SeriesOrigin::venue(Venue::Binance), "D", TimestampRange::all()).unwrap();
    assert_eq!(depth.len(), n as usize, "depth D, every row");
}

/// **The stop flushes every queue, and a held lock costs it one try, never the retry window.** The book
/// series' lock is held across the stop: the quote, trade, depth and other queues are written in full, the
/// book batch gets its one try and is counted, by its own queue's closing report, as discarded; the whole
/// stop takes about one spin, well inside the daemon's flush cap (`crates/vike-datahub/src/recorder.rs`'s
/// `SHUTDOWN_DEADLINE_SECS`, 20 s) and nowhere near the 30 s a running writer would have waited.
#[test]
fn the_stop_flushes_every_queue_and_waits_out_no_lock() {
    let (dir, store) = open_store();
    let reports = Arc::new(std::sync::Mutex::new(Vec::<DropReport>::new()));
    let log = reports.clone();
    let observer: DropObserver =
        Arc::new(move |r: &DropReport| log.lock().unwrap().push(r.clone()));
    // Nothing flushes before the stop.
    let config = RecorderConfig { max_rows: 1_000_000, ..RecorderConfig::default() };
    let (sink, handle) =
        RecorderSink::spawn_with_observer(store.clone(), config, Some(observer)).unwrap();
    let held = hold_book_lock(dir.path(), &store, "HELD");

    let n = 200;
    for i in 0..n {
        let ts = 1_000 + i;
        sink.book_update(polymarket("HELD"), book_row(ts, 2 + i as u64));
        sink.quote(polymarket("Q"), quote(ts, i as f64));
        sink.trade(binance("T"), trade(ts, i as f64));
        sink.l2_snapshot("binance", "D", 0.5, vec![L2BookLevel::new(1.0, 1.0)], Vec::new(), ts);
        sink.record_equity("user", "TOTAL", equity(ts));
    }
    let started = Instant::now();
    handle.shutdown();
    let took = started.elapsed();
    drop(held);

    assert!(
        took < Duration::from_secs(20),
        "the stop took {took:?}: past the daemon's whole flush cap, or waiting out the lock's retry window"
    );
    let all = TimestampRange::all();
    let polymarket_origin = SeriesOrigin::venue(Venue::Polymarket);
    let binance_origin = SeriesOrigin::venue(Venue::Binance);
    assert_eq!(store.scan_quotes(polymarket_origin, "Q", all).unwrap().len(), n as usize, "quote");
    assert_eq!(store.scan_trades(binance_origin, "T", all).unwrap().len(), n as usize, "trade");
    assert_eq!(store.scan_depth(binance_origin, "D", all).unwrap().len(), n as usize, "depth");
    let user = SeriesOrigin::venue(Venue::User);
    assert_eq!(store.scan_equity(user, "TOTAL", all).unwrap().len(), n as usize, "other: equity");
    assert_eq!(books(&store, "HELD").len(), 1, "the held book series took no row: only the seed");

    let reports = reports.lock().unwrap();
    let book: Vec<&DropReport> = reports.iter().filter(|r| r.queue == "book").collect();
    assert_eq!(book.len(), 1, "one closing report, from the book queue: {reports:?}");
    assert!(book[0].final_report);
    assert_eq!(book[0].discarded_delta, n as u64, "the book batch is a counted loss");
    assert_eq!(book[0].dropped_delta, 0);
    assert!(reports.iter().all(|r| r.queue == "book"), "no other queue lost a row: {reports:?}");
}
