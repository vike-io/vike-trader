//! Unit pins for the market-data module's pieces: a user name's class and wire name are its kept row's, the stream
//! route is taken from the class (an unlisted class routes nowhere), the WS URLs and the auth / subscribe frames, the
//! venue half's routing and refusals, what a frame hands a stream (its own key only, by the one price check), and the
//! client on the one market-data engine: one connection per route for every key, the engine's status words, a quote
//! stream's gap on a transport end and `Stale` on the venue's answer, and the venue `error` frames read for the log.

use super::client::action_frame;
use super::decode::{ControlError, decode_control_errors};
use super::*;
use std::assert_matches;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use vike_bridge_core::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusEnd, DataClientBusEngine, DataClientBusFrame, DataClientBusStream,
    DataClientBusVenue, row_for_tests,
};
use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
use vike_bridge_core::data_client::event::{BarKline, DataClientEvent};
use vike_data::market_data_limits::{MarketDataLimits, MarketDataSeed};
use vike_data::{DataClient, DataClientError, DataClientSink};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, Symbol, TickQuote, TickTrade};
use vike_model::feed_status::DataClientConnectionState;
use vike_model::{InstrumentKey, StreamStatus, StreamWord};

use crate::config::AlpacaConfig;
use crate::refusals::RefusalAlpacaFeed;

/// The class and the wire name are the KEPT row's, never the shape of the name (decision 0290): the coin `BTCUSD`
/// is crypto spot spelled `BTC/USD`, the share `AAPL` an equity, and a name with no row (a ticker ending in `BTC`,
/// the venue's own pair) is refused naming the fix.
#[test]
fn the_class_and_the_wire_name_are_the_kept_rows() {
    crate::names::hold_test_rows();
    assert_eq!(class_of("BTCUSD").unwrap(), (AssetClass::CryptoSpot, "BTC/USD".to_string()));
    assert_eq!(class_of("AAPL").unwrap(), (AssetClass::Equity, "AAPL".to_string()));
    for name in ["GBTC", "BTC/USD"] {
        let why = class_of(name).expect_err("a refusal in words");
        assert_eq!(why.id(), crate::refusals::RefusalAlpacaNameId::NotKept, "{name}: {why}");
    }
}

/// The route is a function of the CLASS, and the classes Alpaca does not stream route NOWHERE
/// rather than to whichever endpoint a string test would have picked (`"BTC-PERP"` carries no
/// slash, so the old `contains('/')` test would have opened the EQUITY socket for a perp).
#[test]
fn route_is_taken_from_the_class() {
    assert_eq!(StreamRoute::for_class(AssetClass::CryptoSpot), Some(StreamRoute::Crypto));
    assert_eq!(StreamRoute::for_class(AssetClass::Equity), Some(StreamRoute::Equity));
    // an ETF is `us_equity` on this venue's own `/v1/assets`, and IEX carries its tape
    assert_eq!(StreamRoute::for_class(AssetClass::Etf), Some(StreamRoute::Equity));
    for unlisted in [
        AssetClass::CryptoPerp,
        AssetClass::CryptoFuture,
        AssetClass::Option,
        AssetClass::Fx,
        AssetClass::Future,
        AssetClass::Index,
        AssetClass::PredictionMarket,
        AssetClass::Cfd,
        AssetClass::Bond,
        AssetClass::Fund,
        AssetClass::Warrant,
        AssetClass::Commodity,
        AssetClass::Combo,
    ] {
        assert_eq!(StreamRoute::for_class(unlisted), None, "{unlisted:?} is not listed here");
    }
}

/// ...and the two that DO route are exactly the two this venue's catalog declares, so the
/// routing table and `catalog.rs`'s `asset_classes` cannot drift apart silently.
#[test]
fn every_class_the_catalog_declares_has_a_stream() {
    use vike_catalog::CatalogProvider;

    // Credential-less: `new` does no I/O, and `asset_classes` is the venue's static claim.
    let catalog = crate::catalog::CatalogProviderAlpaca::new(
        &vike_secrets::account_credentials::AccountCredentials::none(),
        &vike_venues::venue_urls::VenueUrls::seed("alpaca"),
    );
    for class in catalog.asset_classes().iter().copied() {
        assert!(
            StreamRoute::for_class(class).is_some(),
            "{class:?} is listed by the catalog but routes to no stream"
        );
    }
}

#[test]
fn websocket_urls_by_route() {
    let h = "wss://stream.data.sandbox.alpaca.markets";
    assert_eq!(websocket_url(h, StreamRoute::Crypto), format!("{h}/v1beta3/crypto/us"));
    // equity must be the free IEX feed, NOT sip (sip → 409 insufficient subscription)
    assert_eq!(websocket_url(h, StreamRoute::Equity), format!("{h}/v2/iex"));
}

/// One key a frame, in the wire name, under its verb's channel: the bytes alpaca has always been sent.
#[test]
fn subscribe_and_unsubscribe_frames() {
    let frame = |action, name| -> serde_json::Value {
        serde_json::from_str(&action_frame(action, &[name])).expect("json")
    };
    assert_eq!(
        frame("subscribe", "quotes:BTC/USD"),
        serde_json::json!({"action": "subscribe", "quotes": ["BTC/USD"]})
    );
    assert_eq!(
        frame("unsubscribe", "trades:AAPL"),
        serde_json::json!({"action": "unsubscribe", "trades": ["AAPL"]})
    );
    assert_eq!(
        frame("subscribe", "bars:ETH/USD"),
        serde_json::json!({"action": "subscribe", "bars": ["ETH/USD"]})
    );
}

#[test]
fn auth_frame_is_oauth_key_bearer_secret() {
    assert_eq!(
        auth_frame("tok-123"),
        serde_json::json!({"action": "auth", "key": "oauth", "secret": "tok-123"})
    );
}

/// A sandbox config with no credentials: nothing here dials.
fn stub_config() -> AlpacaConfig {
    use crate::transport::urls::urls_for;
    use vike_model::AccountTier;

    let env = AccountTier::Paper;
    AlpacaConfig {
        client_id: vike_model::secret::Secret::new(String::new()),
        client_secret: vike_model::secret::Secret::new(String::new()),
        account_id: String::new(),
        env,
        hosts: urls_for(env, &vike_venues::venue_urls::VenueUrls::seed("alpaca"))
            .expect("the seed's sandbox rows"),
    }
}

/// The gatewayhub's `ALPACA_ROW` shape: every class but the book on the route's one connection, one connection per
/// route (two routes), no seed.
fn row() -> MarketDataLimits {
    MarketDataLimits {
        streams_per_connection: [None, Some(64), Some(64), Some(64)],
        max_connections: Some(2),
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        ..row_for_tests("alpaca", 64)
    }
}

/// **A stream routes on its kept row's class, under its wire name, and one this venue cannot serve is refused in words
/// on the caller's thread**: a name with no row (naming the fix), a book, a mark, and a bar of any interval but `1m`.
#[test]
fn a_stream_routes_on_its_rows_stream_and_an_unservable_one_is_refused() {
    crate::names::hold_test_rows();
    let spec = DataClientSpecAlpaca::new(stub_config());
    let one_minute = BarInterval::from_word("1m").expect("1m");
    for (stream, route, name) in [
        (DataClientBusStream::Top(Symbol::new("BTCUSD")), "/v1beta3/crypto/us", "quotes:BTC/USD"),
        (DataClientBusStream::Trades(Symbol::new("AAPL")), "/v2/iex", "trades:AAPL"),
        (DataClientBusStream::Bars(Symbol::new("AAPL"), one_minute), "/v2/iex", "bars:AAPL"),
    ] {
        let wire = spec.wire(&stream).expect("a served stream");
        assert!(wire.route.ends_with(route), "{stream:?}: {}", wire.route);
        assert_eq!(wire.name, name);
    }
    let refused = |stream| spec.wire(&stream).expect_err("refused").rendered();
    assert_eq!(
        refused(DataClientBusStream::Top(Symbol::new("GBTC"))),
        class_of("GBTC").expect_err("no kept row").carried().rendered()
    );
    let book = refused(DataClientBusStream::Book(Symbol::new("BTCUSD")));
    assert!(
        book.contains(&RefusalAlpacaFeed::NoLane { lane: "book".into() }.to_string()),
        "{book}"
    );
    let five = BarInterval::from_word("5m").expect("5m");
    assert_eq!(
        spec.wire(&DataClientBusStream::Bars(Symbol::new("AAPL"), five)).expect_err("5m").text(),
        RefusalAlpacaFeed::BarsOnlyOneMinute.to_string()
    );
    assert!(spec.refuse_bars("1m").is_ok());
    assert!(spec.refuse_bars("5m").is_err());
}

/// **A frame is routed by its own `T` and `S`**: a quote, a print and a bar of a key are that key's stream's, the
/// acks the connection's, a `402`/`406`/`409` the end of the connection in the venue's word, another error a refusal
/// the connection outlives, and a frame of nothing it knows is unnamed.
#[test]
fn a_frame_is_routed_by_its_own_key() {
    let spec = DataClientSpecAlpaca::new(stub_config());
    let named = |frame: &str| match spec.frame_stream(frame) {
        DataClientBusFrame::Stream(name) => name.into_owned(),
        other => format!("{other:?}"),
    };
    assert_eq!(named(r#"[{"T":"q","S":"BTC/USD","bp":1.0,"ap":2.0}]"#), "quotes:BTC/USD");
    assert_eq!(named(r#"[{"T":"t","S":"AAPL","p":1.0,"s":1}]"#), "trades:AAPL");
    assert_eq!(named(r#"[{"T":"b","S":"AAPL","o":1,"h":1,"l":1,"c":1}]"#), "bars:AAPL");
    for ack in
        [r#"[{"T":"success","msg":"connected"}]"#, r#"[{"T":"subscription","quotes":["BTC/USD"]}]"#]
    {
        assert_eq!(spec.frame_stream(ack), DataClientBusFrame::Control, "{ack}");
    }
    for code in [402, 406, 409] {
        let frame = format!(r#"[{{"T":"error","code":{code},"msg":"refused"}}]"#);
        assert_matches!(
            spec.frame_stream(&frame),
            DataClientBusFrame::Ends { end: DataClientBusEnd::Answered, .. },
            "{code}"
        );
    }
    assert_matches!(
        spec.frame_stream(r#"[{"T":"error","code":405,"msg":"symbol limit exceeded"}]"#),
        DataClientBusFrame::Refused(_)
    );
    assert_eq!(spec.frame_stream(r#"[{"T":"d","S":"AAPL"}]"#), DataClientBusFrame::Unnamed);
    assert_eq!(spec.frame_stream("not json"), DataClientBusFrame::Unnamed);
}

/// **A stream takes its own message, by the one price check**: a quote stream its key's quote and no crossed one, a
/// trades stream its print (the engine's trade guard and stamps come after), a bars stream its closed bar.
#[test]
fn a_stream_decodes_its_own_message_by_the_one_price_check() {
    let spec = DataClientSpecAlpaca::new(stub_config());
    let decoded = |stream: DataClientBusStream, frame: &str| {
        let mut events = Vec::new();
        spec.decode(&stream, &mut None, frame, &mut |event, _| events.push(event));
        events
    };
    let btc = Symbol::new("BTCUSD");
    let quote = r#"[{"T":"q","S":"BTC/USD","bp":1.0,"ap":2.0,"bs":1.0,"as":1.0,"t":"2026-07-14T05:39:01Z"}]"#;
    assert_matches!(decoded(DataClientBusStream::Top(btc), quote).as_slice(), [DataClientEvent::Quote(q)] if q.bid == 1.0);
    let crossed = r#"[{"T":"q","S":"BTC/USD","bp":3.0,"ap":2.0,"t":"2026-07-14T05:39:01Z"}]"#;
    assert!(
        decoded(DataClientBusStream::Top(btc), crossed).is_empty(),
        "a crossed quote is dropped"
    );
    let print = r#"[{"T":"t","S":"BTC/USD","p":1.5,"s":0.1,"t":"2026-07-14T05:39:01Z"}]"#;
    assert_matches!(decoded(DataClientBusStream::Trades(btc), print).as_slice(), [DataClientEvent::Trade(t)] if t.price == 1.5);
    let bar =
        r#"[{"T":"b","S":"BTC/USD","o":1,"h":2,"l":1,"c":1.5,"v":3,"t":"2026-07-14T05:39:00Z"}]"#;
    let one_minute = BarInterval::from_word("1m").expect("1m");
    assert_matches!(
        decoded(DataClientBusStream::Bars(btc, one_minute), bar).as_slice(),
        [DataClientEvent::Bar(BarKline { bar, closed: true })] if bar.close == 1.5
    );
    assert!(
        decoded(DataClientBusStream::Top(btc), print).is_empty(),
        "a quote stream takes no print"
    );
}

/// What the client hands the sink, in order.
#[derive(Default)]
struct Recorded(Mutex<Vec<String>>);

impl Recorded {
    fn say(&self, line: String) {
        self.0.lock().unwrap().push(line);
    }

    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl DataClientSink for Recorded {
    fn seed_bars(&self, _: vike_model::SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, key: vike_model::SeriesKey, bar: Bar) {
        let (venue, symbol) = (key.instrument.venue.word(), key.instrument.symbol);
        self.say(format!("close {venue} {symbol} {} {}", key.interval, bar.close));
    }
    fn forming_bar(&self, _: vike_model::SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, _: i64) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.say(format!("last {venue} {symbol} {px}"));
    }
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        let stamped = quote.local_timestamp > 0;
        self.say(format!("quote {venue} {symbol} {} {} {stamped}", quote.symbol, quote.bid));
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        let (venue, symbol) = (key.venue.word(), key.symbol.as_str());
        self.say(format!("trade {venue} {symbol} {} {}", trade.symbol, trade.price));
    }
    fn book(&self, _: InstrumentKey, _: Arc<L2Book>) {}
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        let word = match status {
            StreamStatus::GapStart { .. } => "GapStart",
            StreamStatus::Stale { .. } => "Stale",
            StreamStatus::Live { .. } => "Live",
        };
        self.say(format!("status {venue} {symbol} {stream} {word}"));
    }
}

/// A client on an engine over `wire`, writing to `sink` and counting its wakes.
fn client(
    wire: &Arc<FakeWire>,
    sink: Arc<Recorded>,
) -> (DataClientBusClient<DataClientSpecAlpaca>, Arc<AtomicUsize>) {
    crate::names::hold_test_rows();
    let engine = DataClientBusEngine::with_dial(
        DataClientSpecAlpaca::new(stub_config()),
        row(),
        wire.dial(),
        Arc::new(vike_model::now_ms),
    )
    .expect("the engine serves the alpaca row");
    let wakes = Arc::new(AtomicUsize::new(0));
    let woke = Arc::clone(&wakes);
    let client =
        DataClientBusClient::new(Arc::new(engine), sink as Arc<dyn DataClientSink>, move || {
            woke.fetch_add(1, Ordering::SeqCst);
        });
    (client, wakes)
}

/// `subscribe_book` refuses THROUGH `require_live_verb` (driven off `VenueCapabilities.live_data.book` = false) rather
/// than a hand-rolled message, so its refusal stays pinned to the declared matrix, and a bar of any interval but `1m`
/// is refused in this venue's words; both on the caller's thread, nothing dialled.
#[test]
fn subscribe_book_and_a_non_minute_bar_are_refused() {
    let wire = FakeWire::new();
    let (mut client, _) = client(&wire, Arc::default());
    assert_matches!(
        client.subscribe_book(Symbol::new("BTCUSD")),
        Err(DataClientError::Unsupported(_))
    );
    assert_matches!(
        client.subscribe_bars(Symbol::new("BTCUSD"), BarInterval::from_word("5m").expect("5m")),
        Err(DataClientError::Subscribe(why)) if why.text() == RefusalAlpacaFeed::BarsOnlyOneMinute.to_string()
    );
    assert_matches!(
        client.subscribe_quotes(Symbol::new("GBTC")),
        Err(DataClientError::Subscribe(_))
    );
    assert_eq!(client.held(), 0);
    assert!(wire.conns().is_empty(), "a refusal dials nothing");
    client.shutdown();
}

/// **Every key of a route rides its ONE connection, one frame a key, under the user name** (one connection per key per
/// stream, a second gets `406`): the quotes, the prints and the bars of `BTCUSD` and the quotes of `ETHUSD` are four
/// `subscribe` frames on one crypto connection, a share's quotes the equity route's own; a batch's messages reach each
/// stream as its own (the dial's stream splits a batch, the fake wire hands one message a frame), labelled with the
/// user name, the quote stamped at receipt, the bar's close ticking the bar-close cache ahead of the bar; a key let go
/// is one `unsubscribe`.
#[test]
fn every_key_of_a_route_rides_its_one_connection() {
    let wire = FakeWire::new();
    let sink = Arc::new(Recorded::default());
    let (mut client, wakes) = client(&wire, Arc::clone(&sink));
    let (btc, eth, aapl) = (Symbol::new("BTCUSD"), Symbol::new("ETHUSD"), Symbol::new("AAPL"));
    let quotes = client.subscribe_quotes(btc).expect("quotes");
    client.subscribe_trades(btc).expect("trades");
    client.subscribe_bars(btc, BarInterval::from_word("1m").expect("1m")).expect("bars");
    client.subscribe_quotes(eth).expect("another coin");
    client.subscribe_quotes(aapl).expect("a share");
    wait_until("both routes subscribed", || {
        wire.conns().len() == 2 && wire.conns().iter().map(|c| c.sent().len()).sum::<usize>() == 5
    });
    let crypto = wire.conn_sent("BTC/USD").expect("the crypto connection");
    assert!(crypto.url.ends_with("/v1beta3/crypto/us"), "{}", crypto.url);
    let mut sent = crypto.sent();
    sent.sort();
    assert_eq!(
        sent,
        [
            r#"{"action":"subscribe","bars":["BTC/USD"]}"#,
            r#"{"action":"subscribe","quotes":["BTC/USD"]}"#,
            r#"{"action":"subscribe","quotes":["ETH/USD"]}"#,
            r#"{"action":"subscribe","trades":["BTC/USD"]}"#,
        ]
    );
    let equity = wire.conn_sent("AAPL").expect("the equity connection");
    assert!(equity.url.ends_with("/v2/iex"), "{}", equity.url);
    crypto.push(r#"[{"T":"success","msg":"authenticated"}]"#);
    crypto.push(r#"[{"T":"q","S":"BTC/USD","bp":1.0,"ap":2.0,"t":"2026-07-14T05:39:01Z"}]"#);
    crypto.push(r#"[{"T":"t","S":"BTC/USD","p":1.5,"s":0.1,"t":"2026-07-14T05:39:01Z"}]"#);
    crypto.push(
        r#"[{"T":"b","S":"BTC/USD","o":1,"h":2,"l":1,"c":1.5,"v":3,"t":"2026-07-14T05:39:00Z"}]"#,
    );
    crypto.push(r#"[{"T":"q","S":"ETH/USD","bp":3.0,"ap":4.0,"t":"2026-07-14T05:39:01Z"}]"#);
    wait_until("every message delivered", || sink.lines().len() == 5);
    // Each stream's own lines keep their order (the bar's close ticks the cache ahead of the bar); the trade tape's
    // warm-up may hold its print a moment, so the streams are compared as a set.
    let lines = sink.lines();
    let at = |line: &str| lines.iter().position(|l| l == line).expect(line);
    assert!(at("last alpaca BTCUSD 1.5") < at("close alpaca BTCUSD 1m 1.5"), "{lines:?}");
    let mut sorted = lines.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        [
            "close alpaca BTCUSD 1m 1.5",
            "last alpaca BTCUSD 1.5",
            "quote alpaca BTCUSD BTCUSD 1 true",
            "quote alpaca ETHUSD ETHUSD 3 true",
            "trade alpaca BTCUSD BTCUSD 1.5",
        ]
    );
    assert!(wakes.load(Ordering::SeqCst) >= 4, "a wake per delivered frame");
    client.unsubscribe(quotes);
    wait_until("the unsubscribe", || {
        crypto.sent().iter().any(|s| s == r#"{"action":"unsubscribe","quotes":["BTC/USD"]}"#)
    });
    assert_eq!(wire.conns().len(), 2, "no key opened a second connection of its route");
    client.shutdown();
}

/// **A connection's session says `Connected` on its first frame and its end in the engine's words, and a quote
/// stream's transport end is its gap** (decision 0336): the session's first frame writes `LIVE · Alpaca`; a reset is the
/// stream's `Error` (`{key} ws error (reconnecting): ...`) and a `GapStart` on `quotes` and on the quote tape's hole,
/// which the next connection's first quote closes with `Live`. This is the pin that
/// `crates/vike-ops/tests/venues/feed_success_disclosure_gate.rs`, a text scan of the engine's call site, cannot be.
#[test]
fn a_lanes_session_says_live_on_its_first_frame_and_its_error_in_the_engines_words() {
    let wire = FakeWire::new();
    let sink = Arc::new(Recorded::default());
    let (mut client, _) = client(&wire, Arc::clone(&sink));
    client.subscribe_quotes(Symbol::new("BTCUSD")).expect("quotes");
    wait_until("the subscribe", || wire.conn_sent("BTC/USD").is_some());
    let first = wire.conn_sent("BTC/USD").expect("the connection");
    first.push(r#"[{"T":"subscription","quotes":["BTC/USD"]}]"#);
    wait_until("live", || client.status().state == DataClientConnectionState::Connected);
    assert_eq!(client.status().text, "LIVE · Alpaca");
    first.reset();
    wait_until("the error", || client.status().state == DataClientConnectionState::Error);
    assert!(
        client.status().text.starts_with("BTCUSD quotes ws error (reconnecting): "),
        "{:?}",
        client.status()
    );
    assert_eq!(
        sink.lines(),
        ["status alpaca BTCUSD quotes GapStart", "status alpaca BTCUSD tape-hole GapStart"]
    );
    client.shutdown();
}

/// **The venue's answer is no link outage** (decision 0336): a `406 connection limit exceeded` (another connection on
/// the key) ends the connection, and its quote stream says `Stale` on `quotes` and the tape's hole, never a gap the
/// link dead-man would count; the connection is redialled after the row's backoff all the same.
#[test]
fn a_connection_the_venue_ends_with_its_answer_is_stale_never_a_gap() {
    let wire = FakeWire::new();
    let sink = Arc::new(Recorded::default());
    let (mut client, _) = client(&wire, Arc::clone(&sink));
    client.subscribe_quotes(Symbol::new("BTCUSD")).expect("quotes");
    wait_until("the subscribe", || wire.conn_sent("BTC/USD").is_some());
    let first = wire.conn_sent("BTC/USD").expect("the connection");
    first.push(r#"[{"T":"error","code":406,"msg":"connection limit exceeded"}]"#);
    wait_until("the end", || sink.lines().len() == 2);
    assert_eq!(
        sink.lines(),
        ["status alpaca BTCUSD quotes Stale", "status alpaca BTCUSD tape-hole Stale"]
    );
    assert_eq!(client.status().state, DataClientConnectionState::Error);
    client.shutdown();
}

/// The three error frames this crate's notes record (verified live 2026-07-14) read as their code
/// and text, alone or amid acks, and the same frames still decode to NO data message — the
/// control-frame contract `tests/mapper_data.rs` pins is untouched.
#[test]
fn venue_error_frames_are_read_for_the_log() {
    let limit = r#"[{"T":"error","code":406,"msg":"connection limit exceeded"}]"#;
    assert_eq!(
        decode_control_errors(limit),
        vec![ControlError { code: Some(406), msg: "connection limit exceeded".into() }]
    );
    assert!(decode_websocket_message('c', limit).is_empty());

    let mixed = r#"[{"T":"success","msg":"connected"},{"T":"error","code":402,"msg":"auth failed"},
        {"T":"error","code":409,"msg":"insufficient subscription"}]"#;
    assert_eq!(
        decode_control_errors(mixed),
        vec![
            ControlError { code: Some(402), msg: "auth failed".into() },
            ControlError { code: Some(409), msg: "insufficient subscription".into() },
        ]
    );
}

/// Data frames and acks carry no error, and an error element missing its code or text still reads:
/// the log line names what the venue sent, not what the decoder expected.
#[test]
fn only_error_elements_are_error_frames() {
    let data = r#"[{"T":"q","S":"BTC/USD","bp":1.0,"ap":2.0},{"T":"t","S":"AAPL","p":3.0}]"#;
    assert!(decode_control_errors(data).is_empty());
    assert!(decode_control_errors(r#"[{"T":"success","msg":"authenticated"}]"#).is_empty());
    assert!(decode_control_errors(r#"[{"T":"subscription","trades":["error"]}]"#).is_empty());
    assert_eq!(
        decode_control_errors(r#"[{"T":"error"}]"#),
        vec![ControlError { code: None, msg: String::new() }]
    );
    assert_eq!(
        decode_control_errors(r#"[{"T":"error","code":"406","msg":7}]"#),
        vec![ControlError { code: None, msg: String::new() }],
        "a code that is not a non-negative integer and a non-text msg read as absent"
    );
}

/// Total over hostile text: a non-array, truncated or non-JSON frame that merely CONTAINS the word
/// is empty (never a panic), and the venue's text is cut so one frame cannot flood a log line.
#[test]
fn error_frame_reader_is_total_and_bounded() {
    for hostile in [
        "",
        "error",
        r#""error""#,
        r#"{"T":"error","code":406}"#,
        r#"[{"T":"error","code":406"#,
        r#"["error", null, 3, {"T":["error"]}]"#,
    ] {
        assert!(decode_control_errors(hostile).is_empty(), "{hostile:?}");
    }
    let long = "é".repeat(5_000);
    let frame = format!(r#"[{{"T":"error","code":500,"msg":"{long}"}}]"#);
    let got = decode_control_errors(&frame);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].msg.chars().count(), 200);
}

/// **The order side's pacing is untouched by the market-data engine**: alpaca's order path paces nothing of its own
/// (its rate row declares none, `vike_venues::venue_rate_limits::ALPACA`), and the engine's market-data row paces no
/// subscribe either, so no market-data cost can reach an order call, nor an order call a subscribe.
#[test]
fn the_order_sockets_request_pacing_is_unchanged_by_the_market_data_engine() {
    let orders = vike_venues::venue_rate_limits::ALPACA;
    assert_eq!(orders, vike_venues::venue_rate_limits::VenueRateLimits::NOT_DECLARED);
    assert_eq!(row().subscribe_pacing, None, "the engine's own subscribes go unpaced");
}
