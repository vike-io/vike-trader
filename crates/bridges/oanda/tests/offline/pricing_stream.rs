//! Integration coverage for the OANDA LIVE market-data half: the pricing-stream frame decoders
//! (`vike_oanda::feed::decode`) and the `DataClient` seam they feed, a session client of the one market-data
//! engine over `vike_oanda::feed::OandaBus`.
//!
//! Every payload below is hand-authored against the v20 `GET /v3/accounts/{id}/pricing/stream`
//! response shape (`Accept-Datetime-Format: UNIX`, so `time` is an epoch-seconds STRING) — the
//! same authored-not-exported convention `tests/offline/candles.rs` states, since the retired Python app
//! exported no fixture for this venue. The lanes' lifecycle (reconnect/backoff, heartbeat→freshness, the
//! reopen, the bars poll) is unit-tested inside `feed/feed_tests.rs` where the private seams live; what is
//! proven HERE is the surface a consumer actually touches, on a scripted wire.

use std::assert_matches;
use std::sync::Arc;
use std::time::Duration;
use vike_model::Venue;

use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::DataClientBusEngine;
use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
use vike_data::market_data_limits::{
    MarketDataLimits, MarketDataOwnership, MarketDataPoll, MarketDataSeed, MarketDataSubscribe,
};
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_marketdata::Symbol;
use vike_oanda::OandaConfig;
use vike_oanda::feed::OandaBus;
use vike_oanda::feed::decode::{PricingFrame, decode_pricing_frame, parse_forming_candle};

/// A wire-faithful two-sided `PRICE` frame with a DEEPER ladder than top-of-book, so the
/// "best-first, `[0]` is the top" contract is actually exercised rather than assumed.
fn price_frame() -> serde_json::Value {
    serde_json::from_str(
        r#"{
            "type": "PRICE", "time": "1478012400.250000000", "instrument": "EUR_USD",
            "bids": [{"price": "1.09000", "liquidity": 10000000},
                     {"price": "1.08995", "liquidity": 20000000},
                     {"price": "1.08990", "liquidity": 50000000}],
            "asks": [{"price": "1.09010", "liquidity": 10000000},
                     {"price": "1.09015", "liquidity": 20000000}],
            "closeoutBid": "1.08980", "closeoutAsk": "1.09030",
            "status": "tradeable", "tradeable": true
        }"#,
    )
    .unwrap()
}

#[test]
fn price_frame_decodes_to_top_of_book_l1() {
    let PricingFrame::Quote(q) = decode_pricing_frame(&price_frame()) else {
        panic!("a two-sided PRICE frame must decode to a quote");
    };
    assert_eq!(q.bid, 1.09, "bids[0] — OANDA orders each ladder best-first");
    assert_eq!(q.ask, 1.0901);
    assert_eq!(q.bid_size, 10_000_000.0);
    assert_eq!(q.ask_size, 10_000_000.0);
    assert_eq!(q.timestamp, 1_478_012_400_250, "epoch-SECONDS string → epoch ms");
    assert_eq!(q.symbol, "EUR_USD", "the pure decoder carries the VENUE instrument");
    assert_eq!(q.local_timestamp, 0, "receive time is the pump's to stamp, not the decoder's");
    assert!((q.mid() - 1.09005).abs() < 1e-12);
}

#[test]
fn heartbeat_is_liveness_not_data() {
    let v = serde_json::json!({"type": "HEARTBEAT", "time": "1478012401.000000000"});
    // Distinct from `Other`: the pump treats a heartbeat as transport-alive (it closes a gap and
    // re-judges freshness) while it advances NO data clock — that split is the whole reason this
    // is its own variant rather than a skipped frame.
    assert_eq!(decode_pricing_frame(&v), PricingFrame::Heartbeat { ts: 1_478_012_401_000 });
}

#[test]
fn a_one_sided_or_unpriced_frame_derives_no_quote() {
    // Half a market is not an L1 quote — the same rule the market-data conformance harness pins
    // for the derived-L1 venues ("a one-sided book derives no quote").
    let mut v = price_frame();
    v["bids"] = serde_json::json!([]);
    assert_eq!(decode_pricing_frame(&v), PricingFrame::Other);

    // A non-tradeable halt frame still carries both ladders in practice; what genuinely cannot
    // decode is a ladder whose level has no parseable `price`.
    let v = serde_json::json!({
        "type": "PRICE", "time": "1.0", "instrument": "EUR_USD",
        "bids": [{"liquidity": 100}], "asks": [{"price": "1.09010", "liquidity": 100}]
    });
    assert_eq!(decode_pricing_frame(&v), PricingFrame::Other);
}

#[test]
fn unknown_frame_types_are_skipped_not_guessed_at() {
    for v in [
        serde_json::json!({"type": "SOMETHING_NEW", "time": "1.0"}),
        serde_json::json!({"time": "1.0"}),
        serde_json::json!({}),
    ] {
        assert_eq!(decode_pricing_frame(&v), PricingFrame::Other, "{v}");
    }
}

#[test]
fn forming_candle_complements_the_complete_only_parser() {
    // `parse_candles` (lossless lane) keeps only `complete` candles; `parse_forming_candle`
    // (conflating lane) takes the incomplete tail and nothing else. Together they partition a
    // candles response with no candle counted twice — the property the bar poller relies on.
    let v: serde_json::Value = serde_json::from_str(
        r#"{"candles": [
            {"complete": true,  "volume": 7, "time": "60.0",
             "mid": {"o": "1.1", "h": "1.2", "l": "1.0", "c": "1.15"}},
            {"complete": false, "volume": 3, "time": "120.0",
             "mid": {"o": "1.15", "h": "1.25", "l": "1.14", "c": "1.24"}}
        ]}"#,
    )
    .unwrap();
    let closed = vike_oanda::parse_candles(&v);
    let forming = parse_forming_candle(&v).expect("the incomplete tail is the forming bar");
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].timestamp, 60_000);
    assert_eq!(forming.timestamp, 120_000);
    assert_eq!(forming.close, 1.24);
    assert!(closed.iter().all(|b| b.timestamp != forming.timestamp), "no candle on both lanes");
}

/// oanda's engine row (the gatewayhub's `OANDA_ROW` of `crates/vike-gatewayhub-client/src/market_data_limits.rs`,
/// whose own test pins its numbers), with no dial spacing: a test of this binary builds an engine with no gatewayhub.
fn row() -> MarketDataLimits {
    MarketDataLimits {
        venue: "oanda",
        ownership: MarketDataOwnership::Owned,
        subscribe: MarketDataSubscribe::Reopen,
        streams_per_connection: [None, Some(16), None, Some(1)],
        max_connections: None,
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        reseed_window: Duration::ZERO,
        poll: Some(MarketDataPoll {
            every: Duration::from_secs(5),
            closed_every: Duration::from_secs(60),
        }),
    }
}

/// A session client of an account's engine over a scripted wire (its REST host on port 9, never answered), the wire,
/// and the sink it writes.
fn client() -> (DataClientBusClient<OandaBus>, Arc<FakeWire>, Arc<RecordingSink>) {
    let config = OandaConfig {
        api_token: vike_model::secret::Secret::new("tok".to_string()),
        account_id: "acct-1".to_string(),
        rest_base: "http://127.0.0.1:9".to_string(),
        stream_base: "http://127.0.0.1:9".to_string(),
    };
    let wire = FakeWire::new();
    let engine = DataClientBusEngine::with_dial(
        OandaBus::new(config),
        row(),
        wire.dial(),
        Arc::new(vike_model::now_ms),
    )
    .expect("the engine serves oanda's row");
    let sink = Arc::new(RecordingSink::default());
    let writes = Arc::clone(&sink) as Arc<dyn DataClientSink>;
    (DataClientBusClient::new(Arc::new(engine), writes, || {}), wire, sink)
}

#[test]
fn the_verbs_the_venue_does_not_serve_refuse_from_the_caps_row_and_nothing_is_dialled() {
    // The verbs the venue genuinely does not serve refuse from the DECLARED caps row, before the engine is asked.
    let (mut client, wire, sink) = client();
    for err in [
        client.subscribe_trades(Symbol::new("eurusd")).unwrap_err(),
        client.subscribe_book(Symbol::new("eurusd")).unwrap_err(),
        client.subscribe_depth(Symbol::new("eurusd")).unwrap_err(),
    ] {
        assert_matches!(err, DataClientError::Unsupported(_), "{err}");
    }
    client.begin_shutdown();
    client.shutdown(); // nothing was held — teardown is a no-op, never a hang
    assert!(wire.conns().is_empty(), "nothing dialled");
    assert!(sink.calls().is_empty(), "no stream → no sink traffic");
}

/// **A pair's PRICE line reaches the sink as the subscription's quote**: the stream asked is the pair's kept-row
/// instrument on the account's pricing stream, the quote is labelled with the USER name and stamped with its receive
/// time, and a heartbeat (the connection's frame) is no data.
#[test]
fn a_pairs_price_line_reaches_the_sink_as_its_quote_and_a_heartbeat_is_no_data() {
    crate::kept_list_for_tests();
    let (mut client, wire, sink) = client();
    client.subscribe_quotes(Symbol::new("EURUSD")).expect("held");
    wait_until("the dial", || !wire.conns().is_empty());
    let conn = Arc::clone(&wire.conns()[0]);
    assert!(
        conn.url.ends_with("/v3/accounts/acct-1/pricing/stream?instruments=EUR_USD"),
        "{}",
        conn.url
    );
    conn.push(r#"{"type":"HEARTBEAT","time":"1478012401.000000000"}"#);
    conn.push(&price_frame().to_string());
    wait_until("the quote", || !sink.quotes().is_empty());
    let quotes = sink.quotes();
    assert_eq!(quotes.len(), 1, "the heartbeat is no quote");
    let (venue, symbol, quote) = &quotes[0];
    assert_eq!((venue.as_str(), symbol.as_str()), ("oanda", "EURUSD"));
    assert_eq!((quote.bid, quote.ask), (1.09, 1.0901));
    assert_eq!(quote.timestamp, 1_478_012_400_250, "the venue's own time");
    assert!(quote.local_timestamp > 0, "receive time stamped");
}

#[test]
fn the_declared_capabilities_row_matches_what_the_feed_serves() {
    // The cross-check that keeps `require_live_verb`'s refusals honest: the row a consumer reads
    // (`vike_venues::capabilities_for`) is exactly the set of verbs `OandaBus` serves.
    let capabilities = vike_venues::capabilities_for(Venue::Oanda).live_data;
    assert!(
        capabilities.bars && capabilities.quotes,
        "the split-plane feed serves bars (REST poll) + quotes"
    );
    assert!(!capabilities.trades, "OANDA publishes no trade tape");
    assert!(
        !capabilities.book && !capabilities.depth,
        "the pricing ladder is unsequenced top-of-book, not L2"
    );
}
