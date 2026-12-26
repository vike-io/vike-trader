//! **A recording's bytes are pinned**: a synthetic recording through `RecorderSink` (every kind it
//! buffers, a grouped family, a UTC rollover, a shutdown flush) and the store's other writers over it (a
//! batch straddling a midnight, a keyless append, a superseding pair, a key spent with no rows, a
//! compaction, a retention prune, a WAL record left unpublished), every file of the store folded into ONE
//! digest. The digest was taken on `origin/main` 070e0325b3, before the recorder and the manifest were
//! typed (day numbers, `InstrumentKey` buffers, the commit index, the columns built once): the same part
//! bytes, manifests, delta logs, WAL bytes, commit keys and part names.
//!
//! Deterministic by construction: no flush by age (an hour), at most one buffer of a kind left for the
//! shutdown flush (so each queue's flush order, and with it every commit key's sequence, is the input's:
//! the kinds' writers run side by side, and each numbers only its own flushes), no status marker (a marker
//! carries the wall clock), and a retention cut named by timestamp.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use vike_data::{DataClientSink, HistoryStore, SeriesId};
use vike_marketdata::{Bar, L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade};
use vike_model::InstrumentKey;
use vike_model::SeriesOrigin;
use vike_model::Venue;
use vike_model::{EquitySample, SeriesKey, StoreKindId};
use vike_store::{
    CompactionConfig, HistoryStoreDataFusion, RecorderConfig, RecorderSink, RetentionPolicy,
};

/// The digest of the store [`record`] leaves, as `origin/main` 070e0325b3 wrote it.
///
/// Re-pinned for the parquet 59 → 60 writer (datafusion 56; was `0x0ff1_a103_bd36_e67d`): every manifest,
/// delta log, lock and WAL file is unchanged, and every part keeps its rows, pages and page index. Only each
/// part's footer moved: an f64 column's order is IEEE_754_TOTAL_ORDER (was TYPE_ORDER), its statistics drop
/// the deprecated min/max and add `nan_count`, a zero minimum reads +0.0 (was -0.0), its column index adds
/// `nan_counts`, and a non-null column no longer lists RLE among its encodings (34 to 78 bytes smaller).
///
/// Re-pinned for the bar part's dropped `funding` column (decision 0328, sdk-15; was `0x6abb_45e9_a417_a2a0`):
/// a `kind=bar` part writes `ts`, the prices and `volume` only. The bar codec is the one writer that moved.
///
/// Re-pinned for the recorder's queues by kind (2026-12-18; was `0xf724_c7e4_1c51_9b87`): each queue's writer
/// numbers its own flushes, from its queue's index five apart (`crates/vike-store/src/live_rec/writer.rs`'s
/// `next_sequence`), so a live commit key's last field moved, and with it only the files that carry those keys:
/// the recorder's series' manifests, delta logs and part footers (`COMMIT_KEYS_META`), each the same size or one
/// digit longer. Every lock, the WAL and every series another writer made (oanda's) are byte for byte as before.
const GOLDEN: u64 = 0x6297_ac0e_20e3_c4a9;

const DAY: i64 = 86_400_000;
/// 2026-01-01T00:00:00Z.
const T0: i64 = 1_767_225_600_000;
const TOKEN_A: &str =
    "71321045679252212594626385532706912750332728571942532289631379312455583992563";
const TOKEN_B: &str =
    "52114319501245915516055106046884209969926127482827954674443846427813813222426";

fn quote(ts: i64, bid: f64) -> TickQuote {
    TickQuote {
        timestamp: ts,
        local_timestamp: ts + 7,
        bid,
        ask: bid + 0.25,
        bid_size: 3.0,
        ask_size: 4.0,
        symbol: Default::default(),
    }
}

fn trade(ts: i64, price: f64) -> TickTrade {
    TickTrade {
        timestamp: ts,
        local_timestamp: ts + 3,
        price,
        size: 0.5,
        is_buyer_maker: ts % 2 == 0,
        symbol: Default::default(),
    }
}

fn book(ts: i64, sequence: u64) -> L2BookUpdate {
    let px = 0.4 + sequence as f64 * 0.01;
    L2BookUpdate {
        timestamp: ts,
        local_timestamp: ts + 11,
        sequence,
        kind: if sequence == 1 { L2BookUpdateKind::Snapshot } else { L2BookUpdateKind::Delta },
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(px, 10.0), L2BookLevel::new(px - 0.01, 20.0)],
        asks: vec![L2BookLevel::new(px + 0.01, 30.0)],
        symbol: vike_marketdata::Symbol::default(),
    }
}

fn bar(ts: i64, close: f64) -> Bar {
    Bar {
        timestamp: ts,
        open: close - 0.5,
        high: close + 1.0,
        low: close - 1.5,
        close,
        volume: 12.5,
        symbol: None,
    }
}

fn equity(ts: i64, value: f64) -> EquitySample {
    EquitySample {
        timestamp: ts,
        venue: vike_model::EquitySeries::Total,
        equity: value,
        realized: value - 1.0,
        unrealized: 1.0,
        missing_prices: 0,
    }
}

/// The recording: the recorder's session, then the store's other writers.
fn record(store: &Arc<HistoryStoreDataFusion>) {
    let config = RecorderConfig {
        max_rows: 4,
        max_age: Duration::from_secs(3_600),
        grouping: Some(Arc::new(|venue: &str, _symbol: &str| {
            (venue == "polymarket").then(|| "fam".to_string())
        })),
        record_bars: true,
        ..RecorderConfig::default()
    };
    let (sink, handle) = RecorderSink::spawn(Arc::clone(store), config).unwrap();
    // Quotes across a UTC midnight: a max-rows flush, a rollover flush, a max-rows flush.
    for i in 0..6 {
        sink.quote(
            InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
            quote(T0 + DAY - 6_000 + i * 1_000, 100.0 + i as f64),
        );
    }
    for i in 0..4 {
        sink.quote(
            InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
            quote(T0 + DAY + 1_000 + i * 1_000, 200.0 + i as f64),
        );
    }
    for i in 0..4 {
        sink.trade(
            InstrumentKey::new(Venue::Binance, "BTCUSDT.P"),
            trade(T0 + DAY + 500 + i * 250, 50_000.0 + i as f64),
        );
    }
    // A Polymarket family's book, two tokens interleaved, each a grouped commit; then a grouped quote one.
    for i in 1..=4u64 {
        let ts = T0 + DAY + i as i64 * 100;
        sink.book_update(InstrumentKey::new(Venue::Polymarket, TOKEN_A), book(ts, i));
        sink.book_update(InstrumentKey::new(Venue::Polymarket, TOKEN_B), book(ts + 1, i));
    }
    for i in 0..4 {
        sink.quote(
            InstrumentKey::new(Venue::Polymarket, TOKEN_A),
            quote(T0 + DAY + 50 + i * 100, 0.4 + i as f64 * 0.01),
        );
    }
    for i in 0..4 {
        let px = 49_999.0 + i as f64;
        let bids = vec![L2BookLevel::new(px, 1.0), L2BookLevel::new(px - 1.0, 2.0)];
        let asks = vec![L2BookLevel::new(px + 1.0, 3.0)];
        sink.l2_snapshot("binance", "BTCUSDT.P", 0.1, bids, asks, T0 + DAY + 2_000 + i * 100);
    }
    let series = SeriesKey::from_words("binance", "BTCUSDT.P", "1m").unwrap();
    for i in 0..4 {
        sink.close_bar(series, bar(T0 + DAY + i * 60_000, 50_000.0 + i as f64));
    }
    for i in 0..4 {
        sink.record_equity("portfolio", "TOTAL", equity(T0 + DAY + i * 1_000, 1_000.0 + i as f64));
    }
    // The one buffer the shutdown flushes.
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), quote(T0 + DAY + 9_000, 300.0));
    handle.shutdown();

    // A keyed batch straddling a midnight, out of time order: one part per day.
    let span: Vec<TickQuote> = [3 * DAY + 5, 2 * DAY + 10, 2 * DAY + 20, 3 * DAY + 1, 2 * DAY + 5]
        .iter()
        .map(|&t| quote(T0 + t, 1.1))
        .collect();
    store
        .append_quotes(SeriesOrigin::venue(Venue::Oanda), "EURUSD", &span, Some("golden-span"))
        .unwrap();
    store
        .append_quotes(
            SeriesOrigin::venue(Venue::Oanda),
            "EURUSD",
            &[quote(T0 + 4 * DAY, 1.2)],
            None,
        )
        .unwrap();
    // A provisional commit superseded by its canonical twin; a marker spent with no rows.
    let gbp = |p: f64| vec![quote(T0 + 2 * DAY + 1, p), quote(T0 + 2 * DAY + 2, p)];
    store.append_quotes_superseding("oanda", "GBPUSD", &gbp(1.3), Some("prov"), None).unwrap();
    store
        .append_quotes_superseding("oanda", "GBPUSD", &gbp(1.31), Some("canon"), Some("prov"))
        .unwrap();
    let gbp_id =
        SeriesId::per_symbol(StoreKindId::Quote, SeriesOrigin::venue(Venue::Oanda), "GBPUSD", None);
    store.spend_keys_without_rows(&gbp_id, &["marker-1", "canon"]).unwrap();
    // Four parts of a day merged into one.
    for i in 0..4 {
        let key = format!("jpy-{i}");
        store
            .append_quotes(
                SeriesOrigin::venue(Venue::Oanda),
                "USDJPY",
                &[quote(T0 + 2 * DAY + i, 150.0)],
                Some(&key),
            )
            .unwrap();
    }
    let compact = CompactionConfig { min_parts: 2, ..CompactionConfig::default() };
    store.compact_series(StoreKindId::Quote, "oanda", "USDJPY", None, &compact).unwrap();
    // The span's first day pruned.
    let cut = RetentionPolicy { before_timestamp: Some(T0 + 3 * DAY), max_age_ms: None };
    store.apply_retention(StoreKindId::Quote, "oanda", "EURUSD", None, &cut).unwrap();
    // A keyed append whose publish never happened: its WAL record and its sealed part stay.
    store.set_skip_publish_for_test(true);
    store
        .append_trades(
            SeriesOrigin::venue(Venue::Oanda),
            "EURUSD",
            &[trade(T0 + 5 * DAY, 1.4)],
            Some("golden-wal"),
        )
        .unwrap();
    store.set_skip_publish_for_test(false);
}

/// Every file under `root`, by its path from `root` (`/`-separated), sorted.
fn files(root: &Path, at: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    for entry in std::fs::read_dir(at).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).unwrap();
            let rel: Vec<String> =
                rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            out.push((rel.join("/"), std::fs::read(&path).unwrap()));
        }
    }
}

/// FNV-1a 64 of every file's path, length and bytes, in path order.
fn digest(files: &[(String, Vec<u8>)]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut add = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for (path, bytes) in files {
        add(path.as_bytes());
        add(&(bytes.len() as u64).to_le_bytes());
        add(bytes);
    }
    hash
}

#[test]
fn a_recording_writes_the_bytes_it_always_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    record(&store);
    let mut all = Vec::new();
    files(dir.path(), dir.path(), &mut all);
    all.sort();
    let got = digest(&all);
    let listing: Vec<String> = all
        .iter()
        .map(|(p, b)| format!("{p} {} {:016x}", b.len(), digest(&[(p.clone(), b.clone())])))
        .collect();
    println!("recording_golden: {} files, digest {got:#018x}\n{}", all.len(), listing.join("\n"));
    assert!(
        all.iter().any(|(p, _)| p.ends_with("_wal.arrow")),
        "the unpublished WAL record is pinned too"
    );
    // The recorded closes are filed in the recorder's lane of their series, by the folders `origin/main` wrote
    // them to (the digest pins every byte; this names where they are).
    let bars: Vec<&str> =
        all.iter().map(|(p, _)| p.as_str()).filter(|p| p.starts_with("kind=bar/")).collect();
    let lane = "kind=bar/venue=binance/source=recorder/symbol=BTCUSDT.P/interval=1m/";
    assert!(!bars.is_empty() && bars.iter().all(|p| p.starts_with(lane)), "{bars:?}");
    assert_eq!(got, GOLDEN, "the store's bytes moved: {got:#018x}\n{}", listing.join("\n"));
}
