use super::*;
use std::assert_matches;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use vike_marketdata::L2BookUpdateKind;

// The shared capturing sink (testing-arch Phase 4d) — the canonical copy of the formatted-
// string RecordingSink that used to live inline here; `calls()` renders the same one-line
// forms (tick verbs now carry the full union field set — sizes, maker flag, book_update's
// local_timestamp/tick fields).
use crate::test_support::RecordingSink;

fn fake_bar(close: f64) -> Bar {
    vike_marketdata::test_support::flat_bar_unit_volume(1, close)
}

/// The bar series `venue:symbol:interval`, typed as a feed's subscription holds it.
fn series(venue: &str, symbol: &str, interval: &str) -> SeriesKey {
    SeriesKey::from_words(venue, symbol, interval).expect("a series key")
}

/// A fake venue client: `subscribe_bars` pushes one `seed_bars` + one `close_bar` through the
/// sink given at construction and returns a fresh id; quotes/trades are unsupported;
/// unsubscribe/shutdown just record that they were called. Proves the seam's wiring end to
/// end without any real venue or network.
struct FakeClient {
    sink: Arc<dyn DataClientSink>,
    next_id: AtomicU64,
    unsubscribed: Mutex<Vec<DataClientSubscriptionId>>,
    shutdown_called: Mutex<bool>,
}

impl FakeClient {
    fn new(sink: Arc<dyn DataClientSink>) -> Self {
        Self {
            sink,
            next_id: AtomicU64::new(0),
            unsubscribed: Mutex::new(Vec::new()),
            shutdown_called: Mutex::new(false),
        }
    }
}

impl DataClient for FakeClient {
    fn subscribe_bars(
        &mut self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let key = SeriesKey { instrument: InstrumentKey { venue: Venue::Sim, symbol }, interval };
        self.sink.seed_bars(key, vec![fake_bar(10.0)]);
        self.sink.close_bar(key, fake_bar(11.0));
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        Ok(DataClientSubscriptionId(id))
    }
    fn subscribe_quotes(
        &mut self,
        _symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("fake client serves bars only"))
    }
    fn subscribe_trades(
        &mut self,
        _symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("fake client serves bars only"))
    }
    fn subscribe_book(
        &mut self,
        _symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        Err(DataClientError::Unsupported("fake client serves bars only"))
    }
    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        self.unsubscribed.lock().unwrap().push(id);
    }
    fn shutdown(&mut self) {
        *self.shutdown_called.lock().unwrap() = true;
    }
}

#[test]
fn subscribe_bars_streams_seed_and_close_through_the_sink_and_returns_fresh_ids() {
    let sink = Arc::new(RecordingSink::default());
    let mut client = FakeClient::new(sink.clone());

    let one_minute = vike_marketdata::test_support::bar_interval("1m");
    let id1 = client.subscribe_bars(Symbol::new("BTCUSDT"), one_minute).expect("subscribe ok");
    let id2 = client.subscribe_bars(Symbol::new("ETHUSDT"), one_minute).expect("subscribe ok");
    assert_ne!(id1, id2, "distinct ids per subscribe");

    assert_eq!(
        sink.calls(),
        vec![
            "seed_bars(sim,BTCUSDT,1m,1)".to_string(),
            "close_bar(sim,BTCUSDT,1m,11)".to_string(),
            "seed_bars(sim,ETHUSDT,1m,1)".to_string(),
            "close_bar(sim,ETHUSDT,1m,11)".to_string(),
        ]
    );
}

#[test]
fn quotes_and_trades_are_unsupported_on_the_fake_bars_only_client() {
    let sink = Arc::new(RecordingSink::default());
    let mut client = FakeClient::new(sink);

    match client.subscribe_quotes(Symbol::new("BTCUSDT")) {
        Err(DataClientError::Unsupported(_)) => {}
        other => panic!("expected Unsupported, got {other:?}"),
    }
    match client.subscribe_trades(Symbol::new("BTCUSDT")) {
        Err(DataClientError::Unsupported(_)) => {}
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

#[test]
fn unsubscribe_and_shutdown_are_recorded() {
    let sink = Arc::new(RecordingSink::default());
    let mut client = FakeClient::new(sink);

    let one_minute = vike_marketdata::test_support::bar_interval("1m");
    let id = client.subscribe_bars(Symbol::new("BTCUSDT"), one_minute).expect("subscribe ok");
    client.unsubscribe(id);
    client.shutdown();

    assert_eq!(*client.unsubscribed.lock().unwrap(), vec![id]);
    assert!(*client.shutdown_called.lock().unwrap());
}

#[test]
fn fake_client_book_unsupported() {
    let sink = Arc::new(RecordingSink::default());
    let mut client = FakeClient::new(sink);

    match client.subscribe_book(Symbol::new("BTCUSDT")) {
        Err(DataClientError::Unsupported(_)) => {}
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

#[test]
fn tee_fans_out_in_order() {
    let sink1 = Arc::new(RecordingSink::default());
    let sink2 = Arc::new(RecordingSink::default());
    let tee = DataClientSinkTee(vec![sink1.clone(), sink2.clone()]);

    tee.seed_bars(series("sim", "BTCUSDT", "1m"), vec![fake_bar(10.0)]);
    let key = InstrumentKey::new(Venue::Sim, "BTCUSDT");
    tee.quote(
        key,
        TickQuote {
            timestamp: 1,
            local_timestamp: 0,
            bid: 100.0,
            ask: 101.0,
            bid_size: 1.0,
            ask_size: 2.0,
            symbol: Default::default(),
        },
    );
    tee.trade(
        key,
        TickTrade {
            timestamp: 2,
            local_timestamp: 0,
            price: 100.5,
            size: 0.5,
            is_buyer_maker: true,
            symbol: Default::default(),
        },
    );
    let mut book = L2Book::new(0.5);
    book.apply_snapshot(1, &[L2BookLevel::new(100.0, 1.0)], &[L2BookLevel::new(101.0, 1.0)]);
    tee.book(key, Arc::new(book.clone()));
    // l2_snapshot MUST be fanned out too — it has a default no-op in the trait, so a missing
    // DataClientSinkTee override silently drops every depth snapshot (the DOM book store goes STALE). This
    // assertion is the regression guard for exactly that bug.
    tee.l2_snapshot(
        "sim",
        "BTCUSDT",
        0.5,
        vec![L2BookLevel::new(100.0, 2.0)],
        vec![L2BookLevel::new(101.0, 3.0)],
        7,
    );
    // bar_close_tick likewise defaults to a no-op in the trait — a missing DataClientSinkTee override
    // would silently drop every candle-close tick (the core's bar-close slot goes stale).
    tee.bar_close_tick(key, 100.25, 6);
    tee.book_update(
        key,
        L2BookUpdate {
            timestamp: 8,
            local_timestamp: 9,
            sequence: 3,
            kind: L2BookUpdateKind::Delta,
            tick_size: 0.5,
            bids: vec![L2BookLevel::new(100.0, 2.0)],
            asks: vec![],
            symbol: vike_marketdata::Symbol::default(),
        },
    );

    let expected = vec![
        "seed_bars(sim,BTCUSDT,1m,1)".to_string(),
        "quote:sim:BTCUSDT:100/101:1x2".to_string(),
        "trade:sim:BTCUSDT:100.5/0.5:maker=true".to_string(),
        format!("book:sim:BTCUSDT:{:?}", book.mid()),
        "l2_snapshot(sim,BTCUSDT,0.5,1b/1a,7)".to_string(),
        "bar_close_tick(sim,BTCUSDT,100.25,6)".to_string(),
        "book_update:sim:BTCUSDT:Delta:seq=3:bids=1:asks=0:local_ts_pos=true:tick=0.5".to_string(),
    ];
    assert_eq!(sink1.calls(), expected, "sink1 records every verb in order");
    assert_eq!(sink2.calls(), expected, "sink2 records every verb in order");
}

#[test]
fn stream_status_disclosed_in_gap_order() {
    // The §B disclosure sequence a consumer sees across one outage: seed → close → GapStart →
    // (reconnect + re-seed) → Live. Driven directly here; the feed watchdog produces it live.
    let sink = RecordingSink::default();
    let key = series("binance", "BTCUSDT", "1m");
    sink.seed_bars(key, vec![fake_bar(10.0)]);
    sink.close_bar(key, fake_bar(11.0));
    sink.stream_status(
        "binance",
        "BTCUSDT",
        StreamWord::from_word("1m").expect("a stream word"),
        StreamStatus::GapStart { at_timestamp_ms: 500 },
    );
    sink.seed_bars(key, vec![fake_bar(12.0)]);
    sink.stream_status(
        "binance",
        "BTCUSDT",
        StreamWord::from_word("1m").expect("a stream word"),
        StreamStatus::Live { gap_started_timestamp_ms: Some(500) },
    );
    assert_eq!(
        sink.calls(),
        vec![
            "seed_bars(binance,BTCUSDT,1m,1)".to_string(),
            "close_bar(binance,BTCUSDT,1m,11)".to_string(),
            "stream_status:binance:BTCUSDT:1m:GapStart { at_timestamp_ms: 500 }".to_string(),
            "seed_bars(binance,BTCUSDT,1m,1)".to_string(),
            "stream_status:binance:BTCUSDT:1m:Live { gap_started_timestamp_ms: Some(500) }"
                .to_string(),
        ]
    );
}

/// Seam-growth guard: a sink that implements only the REQUIRED verbs (this file's oldest
/// shape) still compiles and inherits `bar_close_tick` as a no-op — the additive-trait-method
/// contract that keeps every existing sink source-compatible.
#[test]
fn bar_close_tick_defaults_to_a_noop_on_a_minimal_sink() {
    struct MinimalSink;
    impl DataClientSink for MinimalSink {
        fn seed_bars(&self, _k: SeriesKey, _b: Vec<Bar>) {}
        fn close_bar(&self, _k: SeriesKey, _b: Bar) {}
        fn forming_bar(&self, _k: SeriesKey, _b: Bar) {}
        fn mark_tick(&self, _k: InstrumentKey, _p: f64, _t: i64) {}
        fn quote(&self, _k: InstrumentKey, _q: TickQuote) {}
        fn trade(&self, _k: InstrumentKey, _t: TickTrade) {}
        fn book(&self, _k: InstrumentKey, _b: Arc<L2Book>) {}
    }
    // Inherited default: callable, side-effect free, never panics.
    MinimalSink.bar_close_tick(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), 100.0, 1);
    // `data_delay` (decision 0140) grew the same way: a sink that never heard of it compiles and
    // drops the label.
    MinimalSink.data_delay(
        "ibkr",
        "AAPL.SMART.USD",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamDelay::DELAYED,
    );
}

/// A delay label reaches EVERY inner sink of a tee, in order, with its stated lag intact: a tee
/// that inherited the no-op default would silently strip the label from a composed feed.
#[test]
fn tee_fans_data_delay() {
    let s1 = Arc::new(RecordingSink::default());
    let s2 = Arc::new(RecordingSink::default());
    let tee = DataClientSinkTee(vec![s1.clone(), s2.clone()]);
    tee.data_delay(
        "ibkr",
        "AAPL.SMART.USD",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamDelay::Delayed { lag_ms: Some(900_000) },
    );
    tee.data_delay(
        "ibkr",
        "AAPL.SMART.USD",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamDelay::RealTime,
    );
    let want = vec![
        "data_delay:ibkr:AAPL.SMART.USD:quotes:Delayed { lag_ms: Some(900000) }".to_string(),
        "data_delay:ibkr:AAPL.SMART.USD:quotes:RealTime".to_string(),
    ];
    assert_eq!(s1.calls(), want);
    assert_eq!(s2.calls(), want, "DataClientSinkTee fans the label to every inner sink");
    assert_eq!(
        s1.data_delays(),
        vec![
            (
                "ibkr".to_string(),
                "AAPL.SMART.USD".to_string(),
                "quotes".to_string(),
                StreamDelay::Delayed { lag_ms: Some(900_000) }
            ),
            (
                "ibkr".to_string(),
                "AAPL.SMART.USD".to_string(),
                "quotes".to_string(),
                StreamDelay::RealTime
            ),
        ]
    );
}

#[test]
fn tee_fans_stream_status() {
    let s1 = Arc::new(RecordingSink::default());
    let s2 = Arc::new(RecordingSink::default());
    let tee = DataClientSinkTee(vec![s1.clone(), s2.clone()]);
    tee.stream_status(
        "okx",
        "BTC-USDT-SWAP",
        StreamWord::Lane(StreamLabel::Quotes),
        StreamStatus::GapStart { at_timestamp_ms: 7 },
    );
    let want =
        vec!["stream_status:okx:BTC-USDT-SWAP:quotes:GapStart { at_timestamp_ms: 7 }".to_string()];
    assert_eq!(s1.calls(), want);
    assert_eq!(s2.calls(), want, "DataClientSinkTee fans status to every inner sink");
}

/// `require_live_verb` mirrors the declared `VenueCapabilities.live_data` matrix EXACTLY, for every
/// roster venue × lane — the drift-proof the hand-rolled feed refusals lack. Unknown venue
/// ids refuse every lane (fail-closed `UNSUPPORTED` row).
#[test]
fn require_live_verb_is_driven_by_the_declared_matrix() {
    let bars = DataLane::Bars(BarInterval::from_word("1m").expect("an interval word"));
    let lanes: Vec<DataLane> =
        StreamLabel::ALL.into_iter().map(DataLane::Tick).chain([bars]).collect();
    for &v in Venue::BRIDGES {
        let declared = vike_venues::capabilities_for(v).live_data;
        for &lane in &lanes {
            let got = super::require_live_verb(v, lane);
            assert_eq!(
                got.is_ok(),
                declared.supports(lane),
                "{v}/{lane}: helper must mirror the declared row"
            );
            if let Err(e) = got {
                assert_matches!(e, DataClientError::Unsupported(_), "{v}/{lane}: {e}");
            }
        }
    }
    for &lane in &lanes {
        assert!(super::require_live_verb(Venue::User, lane).is_err(), "fail-closed");
    }
    // spot-checks against the known matrix: binance serves depth and quotes but not the lossless
    // book; polymarket the inverse shape (book, no depth)
    let tick = DataLane::Tick;
    assert!(super::require_live_verb(Venue::Binance, tick(StreamLabel::Depth)).is_ok());
    assert!(super::require_live_verb(Venue::Binance, tick(StreamLabel::Quotes)).is_ok());
    assert!(super::require_live_verb(Venue::Binance, tick(StreamLabel::Book)).is_err());
    assert!(super::require_live_verb(Venue::Polymarket, tick(StreamLabel::Book)).is_ok());
    assert!(super::require_live_verb(Venue::Polymarket, tick(StreamLabel::Depth)).is_err());
}

/// A text bar door reads its interval once: every census word parses, and a word no interval names is the declared
/// refusal, as a `Subscribe` error.
#[test]
fn a_bar_door_reads_its_interval_or_refuses_the_word() {
    for word in ["1m", "4h", "1d", "60t", "funding"] {
        assert_eq!(super::bar_interval(word).expect("an interval").to_string(), word);
    }
    for word in ["01m", "1H", "", "60", "tape-hole"] {
        let want = crate::refusals::RefusalData::IntervalUnknown { word: word.to_string() };
        assert_matches!(
            super::bar_interval(word),
            Err(DataClientError::Subscribe(text)) if text == want.carried(),
            "{word:?}"
        );
    }
}

#[test]
fn fixed_symbols_are_one_set_at_every_instant_and_name_no_group() {
    let mut f = SymbolResolverFixed::new(["B", "A", "A"]);
    assert_eq!(f.group(), None, "an explicit list records per-symbol, never grouped");
    let early = f.desired(0).unwrap();
    let late = f.desired(1_800_000_000_000).unwrap();
    assert_eq!(early, late, "the clock changes nothing for an explicit list");
    assert_eq!(early.into_iter().collect::<Vec<_>>(), vec!["A".to_string(), "B".to_string()]);
}

#[test]
fn a_boxed_resolver_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<Box<dyn SymbolResolver>>();
}
