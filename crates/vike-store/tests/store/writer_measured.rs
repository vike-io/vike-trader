//! MEASUREMENTS, print-only (`#[ignore]`): the live recorder's cost per row and a keyed commit's cost per
//! manifest size, each read as the DIFFERENCE of two runs' `perf stat -e instructions:u` (one test per
//! process: `cargo test -p vike-store --release --test store -- --ignored --exact
//! writer_measured::<name>`), so the process, the store's open and the planting cancel out.
//!
//! - `rows_*`: a recorded Polymarket family (64 tokens of 77 digits, 70% book, 20% quotes, grouped) and a
//!   binance trade tape (10%) through `RecorderSink`, each flush DISCARDED by a write floor: the sink, the
//!   channel and the writer's buffers alone. `written_*`: the same rows written, every commit included.
//! - `commits_*`: keyed one-row commits onto a series whose manifest holds 0.5 M or 2 M commit keys of one
//!   length (the Polymarket book tape's shape), planted as JSON.

use std::io::Write;
use std::sync::Arc;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::{DataClientSink, HistoryStore};
use vike_marketdata::{L2BookLevel, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade};
use vike_model::InstrumentKey;
use vike_store::{HistoryStoreDataFusion, RecorderConfig, RecorderSink};

/// 2026-01-01T00:00:00Z.
const T0: i64 = 1_767_225_600_000;

fn quote(ts: i64) -> TickQuote {
    TickQuote {
        timestamp: ts,
        local_timestamp: ts + 7,
        bid: 0.41,
        ask: 0.42,
        bid_size: 3.0,
        ask_size: 4.0,
        symbol: Default::default(),
    }
}

fn trade(ts: i64) -> TickTrade {
    TickTrade {
        timestamp: ts,
        local_timestamp: ts + 3,
        price: 50_000.0,
        size: 0.5,
        is_buyer_maker: false,
        symbol: Default::default(),
    }
}

fn book(ts: i64) -> L2BookUpdate {
    L2BookUpdate {
        timestamp: ts,
        local_timestamp: ts + 11,
        sequence: ts as u64,
        kind: L2BookUpdateKind::Delta,
        tick_size: 0.01,
        bids: vec![L2BookLevel::new(0.41, 10.0), L2BookLevel::new(0.40, 20.0)],
        asks: vec![L2BookLevel::new(0.42, 30.0)],
        symbol: vike_marketdata::Symbol::default(),
    }
}

/// `n` rows through a recorder; `written` false discards every flush at a write floor.
fn rows(n: usize, written: bool) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let floor: vike_store::live_rec::RecorderWriteFloor =
        Arc::new(|| Some("measured: nothing is written".to_string()));
    let config = RecorderConfig {
        // The queues share the cap by kind and the book's is half of it: room for every row of each.
        channel_cap: 2 * (n + 16),
        grouping: Some(Arc::new(|venue: &str, _symbol: &str| {
            (venue == "polymarket").then(|| "fam".to_string())
        })),
        write_floor: (!written).then_some(floor),
        ..RecorderConfig::default()
    };
    let (sink, handle) = RecorderSink::spawn(store, config).unwrap();
    let tokens: Vec<String> = (0..64)
        .map(|i| {
            format!(
                "7132104567925221259462638553270691275033272857194253228963137931245558399{i:04}"
            )
        })
        .collect();
    for i in 0..n {
        let ts = T0 + i as i64;
        let token = &tokens[i % tokens.len()];
        match i % 10 {
            0..=6 => sink.book_update(InstrumentKey::new(Venue::Polymarket, token), book(ts)),
            7 | 8 => sink.quote(InstrumentKey::new(Venue::Polymarket, token), quote(ts)),
            _ => sink.trade(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), trade(ts)),
        }
    }
    assert_eq!(handle.dropped(), 0, "every row reached the writer");
    handle.shutdown();
    println!("writer_measured: {n} rows, written {written}");
}

/// `commits` keyed one-row commits onto a trade series whose manifest holds `keys` keys.
fn commits(keys: usize, commits: usize) {
    const PER_PART: usize = 1_000;
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let series = dir.path().join("kind=trade").join("venue=polymarket").join("symbol=BIG");
    std::fs::create_dir_all(&series).unwrap();
    let key = |seq: usize| {
        let first = T0 + seq as i64 * 2_650;
        format!("live-polymarket-fam-book-{first:013}-{:013}-{seq:08}", first + 2_649)
    };
    let mut json = String::with_capacity(keys * 80);
    json.push_str("{\"format\":3,\"version\":1,\"files\":[");
    for part in 0..keys.div_ceil(PER_PART) {
        let from = part * PER_PART;
        let to = keys.min(from + PER_PART);
        if part > 0 {
            json.push(',');
        }
        json.push_str(&format!(
            "{{\"name\":\"part-c{:08}-000.parquet\",\"date\":\"2025-12-31\",\"ts_min\":{},\"ts_max\":{},\
             \"rows\":17010,\"commit_keys\":[",
            part + 1,
            T0 - 1,
            T0 - 1
        ));
        for seq in from..to {
            if seq > from {
                json.push(',');
            }
            json.push('"');
            json.push_str(&key(seq));
            json.push('"');
        }
        json.push_str("]}");
    }
    json.push_str("]}");
    std::fs::File::create(series.join("_manifest.json"))
        .unwrap()
        .write_all(json.as_bytes())
        .unwrap();
    for c in 0..commits {
        let seq = 90_000_000 + c;
        let written = store
            .append_trades(
                SeriesOrigin::venue(Venue::Polymarket),
                "BIG",
                &[trade(T0 + c as i64)],
                Some(&key(seq)),
            )
            .unwrap();
        assert_eq!(written, 1);
    }
    println!("writer_measured: {commits} commits over {keys} keys");
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn rows_200k() {
    rows(200_000, false);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn rows_1200k() {
    rows(1_200_000, false);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn written_100k() {
    rows(100_000, true);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn written_600k() {
    rows(600_000, true);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn commits_500k_0() {
    commits(500_000, 0);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn commits_500k_1() {
    commits(500_000, 1);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn commits_500k_61() {
    commits(500_000, 61);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn commits_2m_0() {
    commits(2_000_000, 0);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn commits_2m_1() {
    commits(2_000_000, 1);
}

#[test]
#[ignore = "a measurement: run alone under perf stat"]
fn commits_2m_61() {
    commits(2_000_000, 61);
}
