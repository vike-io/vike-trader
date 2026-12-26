//! No live network: the pure decode + the opt-in recorder gate are exercised over a
//! DataFusion-free in-crate trade-capturing [`HistoryStore`] double (HistoryStoreMemory's `append_trades`
//! is an inert stub, so a trade-round-trip needs this local double) plus the shared
//! `RecordingSink`.
use super::*;

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use vike_data::{HistoryStoreError, RecordingSink, SinkCall, TimestampRange};
use vike_model::{SeriesOrigin, Venue};

const DERIBIT: SeriesOrigin = SeriesOrigin::venue(Venue::Deribit);

fn in_range(ts: i64, range: TimestampRange) -> bool {
    range.start.map(|s| ts >= s).unwrap_or(true) && range.end.map(|e| ts <= e).unwrap_or(true)
}

/// A `kind=trade`-capturing [`HistoryStore`]: honors the batch-level `commit_key` idempotency
/// contract (a repeated key is a no-op) and empty-batch fidelity, matching `HistoryStoreDataFusion`.
/// Every other method is an inert stub — this double exists for the DVOL trade seam only.
#[derive(Default)]
struct CaptureStore {
    trades: Mutex<HashMap<(SeriesOrigin, String), Vec<TickTrade>>>,
    seen: Mutex<HashSet<String>>,
}

impl HistoryStore for CaptureStore {
    fn scan_trades(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        let map = self.trades.lock().unwrap();
        let mut out: Vec<TickTrade> = map
            .get(&(venue, symbol.to_string()))
            .map(|rows| rows.iter().filter(|t| in_range(t.timestamp, range)).cloned().collect())
            .unwrap_or_default();
        out.sort_by_key(|r| r.timestamp);
        Ok(out)
    }
    fn append_trades(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        ticks: &[TickTrade],
        commit_key: Option<&str>,
    ) -> Result<usize, HistoryStoreError> {
        if ticks.is_empty() {
            return Ok(0);
        }
        if let Some(k) = commit_key {
            let mut seen = self.seen.lock().unwrap();
            if !seen.insert(k.to_string()) {
                return Ok(0); // already ingested — batch-level no-op
            }
        }
        self.trades
            .lock()
            .unwrap()
            .entry((venue, symbol.to_string()))
            .or_default()
            .extend_from_slice(ticks);
        Ok(ticks.len())
    }
    vike_data::hist_store_stubs!(inert: load_bars, scan_quotes, scan_book_updates,
        scan_symbol_properties, scan_equity, scan_exec_fills, scan_exec_orders, append_bars,
        append_quotes, append_book_updates, append_symbol_properties, append_equity,
        append_exec_fills, append_exec_orders, resample_quotes_to_bars, resample_trades_to_bars);
}

/// A real Deribit `deribit_volatility_index.{index}` subscription frame.
fn dvol_frame(index: &str, ts: i64, vol: f64) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "subscription",
        "params": {
            "channel": format!("deribit_volatility_index.{index}"),
            "data": { "timestamp": ts, "volatility": vol, "index_name": index }
        }
    })
}

fn recorded_marks(sink: &RecordingSink) -> Vec<(String, String, u64, i64)> {
    sink.recorded()
        .into_iter()
        .filter_map(|c| match c {
            SinkCall::MarkTick { venue, symbol, price: px, timestamp: ts } => {
                Some((venue, symbol, px.to_bits(), ts))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn parses_dvol_subscription_frame() {
    let tick = parse_dvol_frame(&dvol_frame("btc_usd", 1_700_000_000_000, 62.5)).expect("parsed");
    assert_eq!(tick.name, "btc_usd");
    assert_eq!(tick.timestamp, 1_700_000_000_000);
    assert_eq!(tick.value.to_bits(), 62.5f64.to_bits());
}

#[test]
fn parse_falls_back_to_channel_suffix_for_index_and_defaults_ts() {
    // No `index_name`/`timestamp` in data: index comes from the channel suffix, ts defaults 0.
    let f = serde_json::json!({
        "method": "subscription",
        "params": {
            "channel": "deribit_volatility_index.eth_usd",
            "data": { "volatility": 70.0 }
        }
    });
    let tick = parse_dvol_frame(&f).expect("parsed");
    assert_eq!(tick.name, "eth_usd");
    assert_eq!(tick.timestamp, 0);
    assert_eq!(tick.value.to_bits(), 70.0f64.to_bits());
}

#[test]
fn parse_rejects_non_dvol_and_malformed_frames() {
    // wrong method
    assert!(parse_dvol_frame(&serde_json::json!({"method": "heartbeat"})).is_none());
    // a user.trades subscription (wrong channel)
    assert!(
        parse_dvol_frame(&serde_json::json!({
            "method": "subscription",
            "params": {"channel": "user.trades.any.any.raw", "data": []}
        }))
        .is_none()
    );
    // a DVOL frame missing the load-bearing `volatility` field
    assert!(
        parse_dvol_frame(&serde_json::json!({
            "method": "subscription",
            "params": {"channel": "deribit_volatility_index.btc_usd", "data": {"timestamp": 1}}
        }))
        .is_none()
    );
    // the subscribe ack (a JSON-RPC response, no `method`)
    assert!(
        parse_dvol_frame(&serde_json::json!({
            "id": 1, "result": ["deribit_volatility_index.btc_usd"]
        }))
        .is_none()
    );
}

#[test]
fn channel_and_symbol_mapping() {
    assert_eq!(dvol_channel("btc"), "deribit_volatility_index.btc_usd");
    assert_eq!(dvol_channel("ETH"), "deribit_volatility_index.eth_usd");
    assert_eq!(dvol_symbol("btc_usd").as_deref(), Some("DVOL-BTC"));
    assert_eq!(dvol_symbol("eth_usd").as_deref(), Some("DVOL-ETH"));
    assert_eq!(dvol_symbol("btc"), None); // no `_usd` suffix
    assert_eq!(dvol_symbol(""), None);
}

#[test]
fn dvol_tick_maps_to_a_trade_row() {
    let row =
        dvol_trade_tick(&VolatilityIndex { timestamp: 123, name: "btc_usd".into(), value: 55.5 });
    assert_eq!(row.timestamp, 123);
    assert_eq!(row.local_timestamp, 123);
    assert_eq!(row.price.to_bits(), 55.5f64.to_bits());
    assert_eq!(row.size.to_bits(), 0.0f64.to_bits());
    assert!(!row.is_buyer_maker);
}

#[test]
fn on_frame_emits_mark_tick_and_records_when_enabled() {
    let sink = RecordingSink::default();
    let store = Arc::new(CaptureStore::default());
    let rec = DvolRecorder::new(store.clone(), true);

    let txt = dvol_frame("btc_usd", 1_700_000_000_000, 62.5).to_string();
    assert_eq!(on_dvol_frame(&txt, &sink, Some(&rec)), WebsocketSessionFrameOutcome::Confirm);

    // live seam: exactly one mark tick under the synthetic DVOL-BTC symbol
    assert_eq!(
        recorded_marks(&sink),
        vec![("deribit".into(), "DVOL-BTC".into(), 62.5f64.to_bits(), 1_700_000_000_000)]
    );
    // store: one trade row, the DVOL value carried as price
    let got = store.scan_trades(DERIBIT, "DVOL-BTC", TimestampRange::all()).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].price.to_bits(), 62.5f64.to_bits());
    assert_eq!(got[0].timestamp, 1_700_000_000_000);
    assert_eq!(got[0].size.to_bits(), 0.0f64.to_bits());
}

#[test]
fn on_frame_emits_mark_tick_but_records_nothing_when_recorder_disabled() {
    let sink = RecordingSink::default();
    let store = Arc::new(CaptureStore::default());
    let rec = DvolRecorder::new(store.clone(), false);

    let txt = dvol_frame("eth_usd", 1_700_000_000_000, 70.0).to_string();
    assert_eq!(on_dvol_frame(&txt, &sink, Some(&rec)), WebsocketSessionFrameOutcome::Confirm);

    // the live-seam mark tick STILL flows (recording is the only opt-in half)
    assert_eq!(
        recorded_marks(&sink),
        vec![("deribit".into(), "DVOL-ETH".into(), 70.0f64.to_bits(), 1_700_000_000_000)]
    );
    // recording OFF ⇒ the store is untouched (byte-identical to no recorder)
    assert!(store.scan_trades(DERIBIT, "DVOL-ETH", TimestampRange::all()).unwrap().is_empty());
}

#[test]
fn on_frame_records_nothing_with_no_recorder() {
    let sink = RecordingSink::default();
    // None recorder: mark tick flows, nothing recorded (the default / unwired shape).
    assert_eq!(
        on_dvol_frame(&dvol_frame("btc_usd", 1, 60.0).to_string(), &sink, None),
        WebsocketSessionFrameOutcome::Confirm
    );
    assert_eq!(recorded_marks(&sink).len(), 1);
}

#[test]
fn on_frame_ignores_junk_and_non_dvol_frames() {
    let sink = RecordingSink::default();
    assert_eq!(on_dvol_frame("not json", &sink, None), WebsocketSessionFrameOutcome::Ignore);
    assert_eq!(
        on_dvol_frame(r#"{"id":1,"result":["ok"]}"#, &sink, None),
        WebsocketSessionFrameOutcome::Ignore
    );
    assert!(recorded_marks(&sink).is_empty(), "an ignored frame emits nothing");
}

#[test]
fn record_same_bucket_twice_is_one_row_next_bucket_lands() {
    let store = Arc::new(CaptureStore::default());
    let rec = DvolRecorder::new(store.clone(), true); // default 60 s cadence
    let t0: i64 = 60_000 * 28_000_000; // a minute-bucket boundary
    let tick =
        |ts: i64, vol: f64| VolatilityIndex { timestamp: ts, name: "btc_usd".into(), value: vol };

    rec.record("DVOL-BTC", &tick(t0, 60.0));
    rec.record("DVOL-BTC", &tick(t0 + 30_000, 61.0)); // same minute bucket → dropped
    assert_eq!(store.scan_trades(DERIBIT, "DVOL-BTC", TimestampRange::all()).unwrap().len(), 1);

    rec.record("DVOL-BTC", &tick(t0 + 60_000, 62.0)); // next minute → a second sample lands
    assert_eq!(store.scan_trades(DERIBIT, "DVOL-BTC", TimestampRange::all()).unwrap().len(), 2);
}

#[test]
fn disabled_record_writes_nothing() {
    let store = Arc::new(CaptureStore::default());
    let rec = DvolRecorder::new(store.clone(), false);
    rec.record("DVOL-BTC", &VolatilityIndex { timestamp: 1, name: "btc_usd".into(), value: 60.0 });
    assert!(store.scan_trades(DERIBIT, "DVOL-BTC", TimestampRange::all()).unwrap().is_empty());
}

/// D4: the gate and the cadence are the CALLER's parameters — nothing reads the environment.
#[test]
fn with_cadence_takes_the_gate_and_the_cadence() {
    let store = Arc::new(CaptureStore::default());
    assert!(!DvolRecorder::with_cadence(store.clone(), false, 5_000).enabled());
    assert!(DvolRecorder::with_cadence(store.clone(), true, 5_000).enabled());
    assert_eq!(DvolRecorder::with_cadence(store.clone(), true, 5_000).cadence_ms(), 5_000);
    assert_eq!(
        DvolRecorder::with_cadence(store.clone(), true, 0).cadence_ms(),
        1,
        "0 clamps to 1 ms"
    );
    assert_eq!(DvolRecorder::new(store, true).cadence_ms(), DEFAULT_DVOL_CADENCE_MS);
}

/// The DVOL lane subscribes through `feed::decode::public_subscribe_frame`, the one keyless
/// `public/subscribe` frame (the options lane too): the whole frame, its fixed `id` sentinel included.
#[test]
fn public_subscribe_frame_shape() {
    let channels = [dvol_channel("btc"), dvol_channel("eth")];
    let sub = crate::feed::decode::public_subscribe_frame(&channels);
    let v: Value = serde_json::from_str(&sub).unwrap();
    let want = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "public/subscribe",
        "params": {"channels": ["deribit_volatility_index.btc_usd", "deribit_volatility_index.eth_usd"]},
    });
    assert_eq!(v, want);
}

/// **A dropped DVOL feed stops and joins its thread** (B37): once the drop returns, the thread has
/// ended and let go of its sink. Nothing listens on port 1 of the loopback, so the feed only redials.
/// It used to detach the thread, which kept redialling and held the sink for the process's life.
#[test]
fn a_dropped_dvol_feed_stops_and_joins_its_thread() {
    let sink = Arc::new(RecordingSink::default());
    let feed = spawn_deribit_feed_dvol(
        "ws://127.0.0.1:1/ws/api/v2".into(),
        vec!["btc".into()],
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        None,
    );
    drop(feed);
    assert_eq!(Arc::strong_count(&sink), 1, "the feed thread ended and dropped its sink");
}
