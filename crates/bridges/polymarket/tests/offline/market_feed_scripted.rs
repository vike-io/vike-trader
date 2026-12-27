//! Polymarket's market data on the one market-data engine, offline: the REAL venue half (`vike_polymarket::feed`'s
//! `PolymarketBus`: its reader, decoders, record and subscribe forms) and the REAL engine and session client, over a
//! fake wire (`vike_bridge_core::data_client::bus::testing::FakeWire`) the test pushes frames into, behind the
//! production dial's own frame layer (`vike_polymarket::feed::split_dial`). Nothing is dialled and no REST is read: each
//! token's tick is handed in.
//!
//! What is pinned: the book lane's exact emission order (its book, then the frame's records, then its derived quote),
//! the recorded `Snapshot`/`Delta`/anchor chain (contiguous per token, across a reconnect), the quotes and trades
//! lanes, a frame naming several tokens landing on each token's own stream, a token joining and leaving an open
//! connection in place, the health a drop says per lane, a `tick_size_change` re-grid that outlives a reconnect, and a
//! book lane refused when its token's tick cannot be read.
//!
//! `tick_size = 1.0` in most tests: whole-number prices quantize with no float rounding, so every assertion is exact.

use std::sync::Arc;

use serde_json::{Value, json};
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::DataClientBusEngine;
use vike_bridge_core::data_client::bus::testing::{FakeWire, FakeWireConn, wait_until};
use vike_data::{DataClient, DataClientError, DataClientSink, RecordingSink};
use vike_marketdata::{L2BookUpdateKind, Symbol};
use vike_model::StreamStatus;
use vike_polymarket::feed::{PolymarketBus, engine_row_for_tests, split_dial};
use vike_venues::venue_urls::VenueUrls;

use crate::frames::price_change_frame;

const TOKEN: &str = "111";
const OTHER: &str = "222";

/// The book lane's synthetic-anchor cadence, the venue half's private constant (a test builds 512 deltas).
const ANCHOR_EVERY_DELTAS: u64 = 512;

/// A session client of polymarket's engine at `per` tokens a connection over `wire`, every token's tick `tick`.
fn feed(
    wire: &Arc<FakeWire>,
    per: usize,
    tick: f64,
) -> (Arc<DataClientBusEngine<PolymarketBus>>, Arc<RecordingSink>, DataClientBusClient<PolymarketBus>)
{
    let bus = PolymarketBus::new(&VenueUrls::seed("polymarket"))
        .expect("the seed holds the feed's rows")
        .with_tick_read(move |_| Some(tick));
    let dial = split_dial(wire.dial());
    let engine = DataClientBusEngine::with_dial(
        bus,
        engine_row_for_tests(per),
        dial,
        Arc::new(vike_model::now_ms),
    )
    .expect("the engine serves polymarket's row");
    let engine = Arc::new(engine);
    let sink = Arc::new(RecordingSink::default());
    let client = DataClientBusClient::new(
        Arc::clone(&engine),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    (engine, sink, client)
}

/// The `n`-th connection the engine dialled (from 0), once it has sent its first message.
fn conn(wire: &FakeWire, n: usize) -> Arc<FakeWireConn> {
    wait_until("the connection's subscribe", || {
        wire.conns().get(n).is_some_and(|c| !c.sent().is_empty())
    });
    Arc::clone(&wire.conns()[n])
}

fn book_frame(token: &str, bids: &[(&str, &str)], asks: &[(&str, &str)]) -> Value {
    let levels = |arr: &[(&str, &str)]| -> Value {
        arr.iter().map(|(p, s)| json!({"price": p, "size": s})).collect()
    };
    json!({"event_type": "book", "asset_id": token, "bids": levels(bids), "asks": levels(asks)})
}

fn last_trade_frame(token: &str, price: &str, size: &str, side: Option<&str>) -> Value {
    let mut v =
        json!({"event_type": "last_trade_price", "asset_id": token, "price": price, "size": size});
    if let Some(s) = side {
        v["side"] = Value::String(s.to_string());
    }
    v
}

fn push(conn: &FakeWireConn, frame: &Value) {
    conn.push(&frame.to_string());
}

/// Wait until `sink` holds `n` calls, then all of them.
fn calls(sink: &RecordingSink, n: usize) -> Vec<String> {
    wait_until("the calls", || sink.calls().len() >= n);
    sink.calls()
}

/// **The book lane's exact emission order**: each applied frame's book, then its record, then its derived quote when
/// the top moved; a print, a junk frame and a deeper-level change say only what they must; a whole book replaces.
#[test]
fn book_mode_full_scripted_flow_matches_the_exact_emission_sequence() {
    let wire = FakeWire::new();
    let (_engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_book(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    assert_eq!(c.sent(), [r#"{"assets_ids":["111"],"type":"market"}"#], "the market subscription");
    push(&c, &book_frame(TOKEN, &[("51", "100")], &[("55", "40")]));
    push(&c, &price_change_frame(&[(TOKEN, "54", "90", "SELL")]));
    push(&c, &price_change_frame(&[(TOKEN, "40", "20", "BUY"), (TOKEN, "60", "15", "SELL")]));
    push(&c, &last_trade_frame(TOKEN, "52", "5", Some("BUY")));
    c.push("not json at all");
    push(&c, &book_frame(TOKEN, &[("60", "10")], &[("62", "5")]));
    let snapshot = |seq| {
        format!(
            "book_update:polymarket:111:Snapshot:seq={seq}:bids=1:asks=1:local_ts_pos=true:tick=1"
        )
    };
    let delta = |seq, bids| {
        format!(
            "book_update:polymarket:111:Delta:seq={seq}:bids={bids}:asks=1:local_ts_pos=true:tick=1"
        )
    };
    assert_eq!(
        calls(&sink, 11),
        [
            "book:polymarket:111:Some(53.0)".to_string(),
            snapshot(1),
            "quote:polymarket:111:51/55:100x40".to_string(),
            "book:polymarket:111:Some(52.5)".to_string(),
            delta(2, 0),
            "quote:polymarket:111:51/54:100x90".to_string(),
            "book:polymarket:111:Some(52.5)".to_string(),
            delta(3, 1),
            "book:polymarket:111:Some(61.0)".to_string(),
            snapshot(4),
            "quote:polymarket:111:60/62:10x5".to_string(),
        ],
        "the top unchanged says no quote; a print and junk say nothing on the book lane"
    );
}

/// **A frame naming several tokens lands on each token's own stream**: the other token's entry is no stream this
/// connection holds, and never reaches this one.
#[test]
fn multi_asset_price_change_frame_applies_only_the_subscribed_token() {
    let wire = FakeWire::new();
    let (engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_book(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    push(&c, &book_frame(TOKEN, &[("51", "100")], &[("55", "40")]));
    push(&c, &price_change_frame(&[(TOKEN, "54", "90", "SELL"), ("999", "1", "1", "BUY")]));
    let said = calls(&sink, 6);
    assert_eq!(
        said[3..],
        [
            "book:polymarket:111:Some(52.5)".to_string(),
            "book_update:polymarket:111:Delta:seq=2:bids=0:asks=1:local_ts_pos=true:tick=1"
                .to_string(),
            "quote:polymarket:111:51/54:100x90".to_string(),
        ]
    );
    wait_until("the other token's frame dropped", || engine.unroutable() == 1);
}

/// **The recordable stream**: one `Snapshot` per `book` frame, one `Delta` per `price_change` (RAW wire levels), and a
/// synthetic whole-book `Snapshot` anchor every 512 deltas, every sequence the last one's plus 1; each frame's record
/// comes before its quote, and every record carries the book's tick.
#[test]
fn book_mode_emits_recordable_updates_with_synthetic_anchors() {
    let wire = FakeWire::new();
    let (_engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_book(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    push(&c, &book_frame(TOKEN, &[("5000", "100")], &[("6000", "100")]));
    for i in 0..ANCHOR_EVERY_DELTAS {
        let frame = if i == 0 {
            price_change_frame(&[(TOKEN, "5500", "10", "SELL")])
        } else {
            let price = (4000 - i as i64).to_string();
            price_change_frame(&[(TOKEN, &price, "10", "BUY")])
        };
        push(&c, &frame);
    }
    wait_until("every record", || sink.book_updates().len() as u64 == ANCHOR_EVERY_DELTAS + 2);
    let updates: Vec<_> = sink.book_updates().into_iter().map(|(_, _, u)| u).collect();
    let chain: Vec<u64> = updates.iter().map(|u| u.sequence).collect();
    assert_eq!(chain, (1..=ANCHOR_EVERY_DELTAS + 2).collect::<Vec<_>>(), "contiguous, +1 each");
    assert_eq!(updates[0].kind, L2BookUpdateKind::Snapshot);
    assert!(
        updates[1..=ANCHOR_EVERY_DELTAS as usize].iter().all(|u| u.kind == L2BookUpdateKind::Delta)
    );
    let anchor = updates.last().expect("the anchor");
    assert_eq!(anchor.kind, L2BookUpdateKind::Snapshot);
    assert_eq!((anchor.bids.len(), anchor.asks.len()), (512, 2), "the WHOLE folded book");
    assert!(updates.iter().all(|u| u.tick_size == 1.0 && u.local_timestamp > 0));
    let said = sink.calls();
    let ordered: Vec<&String> =
        said.iter().filter(|c| c.starts_with("book_update:") || c.starts_with("quote:")).collect();
    let quotes: Vec<usize> = ordered
        .iter()
        .enumerate()
        .filter(|(_, c)| c.starts_with("quote:"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(quotes.len(), 2, "two frames moved the top");
    assert!(quotes.iter().all(|&i| i > 0 && ordered[i - 1].starts_with("book_update:")));
}

/// **The quotes lane**: the same fold and change-gated quote, and never a book or a record.
#[test]
fn quotes_mode_never_calls_book_only_the_derived_quote() {
    let wire = FakeWire::new();
    let (_engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_quotes(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    push(&c, &book_frame(TOKEN, &[("10", "5")], &[("12", "3")]));
    push(&c, &price_change_frame(&[(TOKEN, "11", "2", "SELL")]));
    push(&c, &price_change_frame(&[(TOKEN, "5", "1", "BUY")]));
    push(&c, &book_frame(TOKEN, &[("20", "1")], &[("21", "1")]));
    assert_eq!(
        calls(&sink, 3),
        [
            "quote:polymarket:111:10/12:5x3".to_string(),
            "quote:polymarket:111:10/11:5x2".to_string(),
            "quote:polymarket:111:20/21:1x1".to_string(),
        ]
    );
}

/// **The trades lane**: every `last_trade_price` is one print, its maker side read off the taker's (a taker SELL: the
/// buyer made; no side: a taker buy); book frames say nothing there.
#[test]
fn trades_mode_ignores_book_frames_and_emits_every_last_trade() {
    let wire = FakeWire::new();
    let (_engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_trades(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    push(&c, &book_frame(TOKEN, &[("51", "100")], &[("55", "40")]));
    push(&c, &last_trade_frame(TOKEN, "0.52", "3", Some("SELL")));
    push(&c, &price_change_frame(&[(TOKEN, "50", "10", "BUY")]));
    push(&c, &last_trade_frame(TOKEN, "0.53", "1", None));
    assert_eq!(
        calls(&sink, 2),
        [
            "trade:polymarket:111:0.52/3:maker=true".to_string(),
            "trade:polymarket:111:0.53/1:maker=false".to_string(),
        ]
    );
}

/// The wire `timestamp` (a string, or a number) lands on the derived quote and on the print.
#[test]
fn wire_timestamp_threads_through_to_emitted_ticks() {
    let wire = FakeWire::new();
    let (_engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_quotes(Symbol::new(TOKEN)).expect("held");
    client.subscribe_trades(Symbol::new(TOKEN)).expect("held");
    let mut book = book_frame(TOKEN, &[("51", "100")], &[("55", "40")]);
    book["timestamp"] = json!("1700000000000");
    let mut trade = last_trade_frame(TOKEN, "0.53", "1", None);
    trade["timestamp"] = json!(1_700_000_000_001_i64);
    // Each class has its own connection, dialled in either order: each gets both frames, and reads its own.
    for c in [conn(&wire, 0), conn(&wire, 1)] {
        push(&c, &book);
        push(&c, &trade);
    }
    wait_until("the quote and the print", || {
        !sink.quotes().is_empty() && !sink.trades().is_empty()
    });
    assert_eq!(sink.quotes()[0].2.timestamp, 1_700_000_000_000);
    assert_eq!(sink.trades()[0].2.timestamp, 1_700_000_000_001);
}

/// ⚠ **A token joining or leaving an open connection is ONE message in place, never a re-dial**: the second token's
/// `subscribe` and its `unsubscribe` go out on the connection the first opened, which the engine never dials again.
#[test]
fn a_token_change_subscribes_in_place_and_re_dials_nothing() {
    let wire = FakeWire::new();
    let (engine, _sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_book(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    let other = client.subscribe_book(Symbol::new(OTHER)).expect("held");
    wait_until("the in-place subscribe", || c.sent().len() == 2);
    client.unsubscribe(other);
    wait_until("the in-place unsubscribe", || c.sent().len() == 3);
    assert_eq!(
        c.sent(),
        [
            r#"{"assets_ids":["111"],"type":"market"}"#,
            r#"{"assets_ids":["222"],"operation":"subscribe"}"#,
            r#"{"assets_ids":["222"],"operation":"unsubscribe"}"#,
        ]
    );
    assert_eq!(wire.conns().len(), 1, "nothing was dialled again");
    assert_eq!(engine.connections()[0].streams, [TOKEN.to_string()]);
}

/// **Two tokens on one connection keep their own records**: the snapshot array a subscribe brings and a
/// `price_change` naming both land on each token's stream, and each token's sequence is its own, contiguous.
#[test]
fn two_tokens_on_one_connection_keep_their_own_sequences() {
    let wire = FakeWire::new();
    let (engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_book(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    client.subscribe_book(Symbol::new(OTHER)).expect("held");
    wait_until("both subscribed", || c.sent().len() == 2);
    let books = Value::Array(vec![
        book_frame(TOKEN, &[("5", "1")], &[("7", "1")]),
        book_frame(OTHER, &[("2", "1")], &[("3", "1")]),
    ]);
    push(&c, &books);
    push(&c, &price_change_frame(&[(TOKEN, "6", "1", "BUY"), (OTHER, "1", "1", "BUY")]));
    push(&c, &price_change_frame(&[(TOKEN, "4", "1", "BUY")]));
    wait_until("five records", || sink.book_updates().len() == 5);
    let of = |token: &str| -> Vec<(L2BookUpdateKind, u64)> {
        let updates = sink.book_updates().into_iter().filter(|(_, s, _)| s == token);
        updates.map(|(_, _, u)| (u.kind, u.sequence)).collect()
    };
    use L2BookUpdateKind::{Delta, Snapshot};
    assert_eq!(of(TOKEN), [(Snapshot, 1), (Delta, 2), (Delta, 3)]);
    assert_eq!(of(OTHER), [(Snapshot, 1), (Delta, 2)]);
    assert_eq!(engine.connections().len(), 1);
}

/// ⚠ **A drop says each lane's gap, and its first frame back closes it**: the book's `GapStart` on `book` and `Live` at
/// its first book after; the trades' on `trades`, `Live` at the reconnect's `book` frame (no print needed); the book's
/// record runs on contiguous across the drop, and the subscribe's book says its quote again though the top is the
/// same.
#[test]
fn a_drop_says_each_lanes_gap_and_its_first_frame_back_closes_it() {
    let wire = FakeWire::new();
    let (_engine, sink, mut client) = feed(&wire, 50, 1.0);
    client.subscribe_book(Symbol::new(TOKEN)).expect("held");
    client.subscribe_trades(Symbol::new(TOKEN)).expect("held");
    // The book's and the trades' connections, dialled in either order: each gets the same frames.
    let book = book_frame(TOKEN, &[("51", "100")], &[("55", "40")]);
    let (b0, t0) = (conn(&wire, 0), conn(&wire, 1));
    push(&b0, &book);
    push(&t0, &book);
    wait_until("the first quote", || sink.quotes().len() == 1);
    b0.reset();
    t0.reset();
    let (b1, t1) = (conn(&wire, 2), conn(&wire, 3));
    push(&b1, &book);
    push(&t1, &book);
    wait_until("the quote again", || sink.quotes().len() == 2);
    let words = |word: &str| -> Vec<&'static str> {
        wait_until("both words", || {
            sink.stream_statuses().iter().filter(|(_, _, w, _)| w == word).count() == 2
        });
        let statuses = sink.stream_statuses().into_iter().filter(|(_, _, w, _)| w == word);
        statuses
            .map(|(.., s)| match s {
                StreamStatus::GapStart { .. } => "gap",
                StreamStatus::Live { .. } => "live",
                StreamStatus::Stale { .. } => "stale",
            })
            .collect()
    };
    assert_eq!(words("book"), ["gap", "live"]);
    assert_eq!(words("trades"), ["gap", "live"]);
    let chain: Vec<u64> = sink.book_updates().into_iter().map(|(_, _, u)| u.sequence).collect();
    assert_eq!(chain, [1, 2], "the record's chain runs on across the reconnect");
}

/// ⚠ **A `tick_size_change` moves the book onto the venue's new grid, records a snapshot there, and the new grid
/// outlives a reconnect**: a price only the finer grid holds keeps its digits, and the book after the drop is built on
/// the new tick, never the read one. The same tick again changes and records nothing.
#[test]
fn a_tick_size_change_regrids_the_book_and_the_new_grid_outlives_a_reconnect() {
    let wire = FakeWire::new();
    let (_engine, sink, mut client) = feed(&wire, 50, 0.01);
    client.subscribe_book(Symbol::new(TOKEN)).expect("held");
    let c = conn(&wire, 0);
    push(&c, &book_frame(TOKEN, &[("0.52", "10")], &[("0.6", "20")]));
    let change = json!({"event_type": "tick_size_change", "asset_id": TOKEN,
        "old_tick_size": "0.01", "new_tick_size": "0.001"});
    push(&c, &change);
    push(&c, &price_change_frame(&[(TOKEN, "0.523", "5", "BUY")]));
    push(&c, &change);
    wait_until("three records", || sink.book_updates().len() == 3);
    c.reset();
    let back = conn(&wire, 1);
    push(&back, &book_frame(TOKEN, &[("0.515", "1")], &[("0.6", "1")]));
    wait_until("the book after the drop", || sink.book_updates().len() == 4);
    let ticks: Vec<f64> = sink.book_updates().into_iter().map(|(_, _, u)| u.tick_size).collect();
    assert_eq!(
        ticks,
        [0.01, 0.001, 0.001, 0.001],
        "a re-grid, a delta on it, the reconnect's book on it"
    );
    let books = sink.books();
    let last = &books.last().expect("a book").2;
    assert_eq!(last.tick_size, 0.001);
    assert_eq!(last.best_bid().map(|level| level.price), Some(0.515), "the finer grid's digits");
}

/// **NO GUESSED TICK** (owner, 2026-11-13): a book lane whose token's tick cannot be read is refused in words and
/// dials nothing; its quotes and trades lanes, which need no market tick, are served.
#[test]
fn a_book_lane_whose_tick_cannot_be_read_is_refused() {
    let wire = FakeWire::new();
    let bus =
        PolymarketBus::new(&VenueUrls::seed("polymarket")).expect("rows").with_tick_read(|_| None);
    let engine = DataClientBusEngine::with_dial(
        bus,
        engine_row_for_tests(50),
        split_dial(wire.dial()),
        Arc::new(vike_model::now_ms),
    )
    .expect("served");
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(Arc::new(engine), sink, || {});
    let refused = client.subscribe_book(Symbol::new(TOKEN)).expect_err("no tick");
    let DataClientError::Subscribe(why) = &refused else { panic!("{refused:?}") };
    assert!(why.text().contains("no tick size could be read for token 111"), "{why}");
    assert!(wire.conns().is_empty(), "nothing was dialled");
    client.subscribe_quotes(Symbol::new(TOKEN)).expect("the quotes need no tick");
}
