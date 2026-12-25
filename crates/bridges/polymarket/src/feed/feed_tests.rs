//! The venue half's own pieces, offline: one token a frame and the two subscribe forms (`super::frames`), the reader,
//! the routes and names, the voice, and the `ws_tokens_per_socket` row. The engine-driven flows (records, quotes,
//! prints, health, in-place subscribes) are `crates/bridges/polymarket/tests/offline/market_feed_scripted.rs`'s.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusFrame, DataClientBusStream, DataClientBusVenue,
};
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketStream;
use vike_bridge_core::websocket_session::user::WebsocketSessionUserError;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_utility::errors::Declared;
use vike_venues::venue_fields::WS_TOKENS_PER_SOCKET;
use vike_venues::venue_urls::VenueUrls;

use super::frames::{SEED_MARK, WebsocketSessionMarketStreamSplit, split_frame};
use super::{FRESHNESS_THRESHOLD_TRADES, PolymarketBus, ROUTE_BOOK, tokens_per_socket};

fn bus() -> PolymarketBus {
    PolymarketBus::new(&VenueUrls::seed("polymarket")).expect("the seed holds the feed's rows")
}

fn parsed(frames: &[String]) -> Vec<Value> {
    frames.iter().map(|f| serde_json::from_str(f).expect("json")).collect()
}

/// **A `price_change` naming several tokens is one frame per token**, each token's entries in their order and the
/// frame's own fields kept; a frame of one token passes as it came, and so does text that is no JSON (the `PONG`).
#[test]
fn a_price_change_of_several_tokens_is_one_frame_per_token() {
    let frame =
        json!({"event_type": "price_change", "market": "0xm", "timestamp": "7", "price_changes": [
            {"asset_id": "1", "price": "0.5", "size": "1", "side": "BUY"},
            {"asset_id": "2", "price": "0.4", "size": "2", "side": "SELL"},
            {"asset_id": "1", "price": "0.6", "size": "3", "side": "SELL"},
        ]})
        .to_string();
    let split = parsed(&split_frame(&frame, &mut HashSet::new()));
    assert_eq!(split.len(), 2, "{split:?}");
    let assets = |v: &Value| -> Vec<String> {
        v["price_changes"].as_array().unwrap().iter().map(|c| c["price"].to_string()).collect()
    };
    assert_eq!(assets(&split[0]), ["\"0.5\"", "\"0.6\""], "token 1's two entries, in order");
    assert_eq!(assets(&split[1]), ["\"0.4\""]);
    assert!(split.iter().all(|v| v["timestamp"] == "7" && v["market"] == "0xm"));

    let one =
        json!({"event_type": "price_change", "price_changes": [{"asset_id": "1"}]}).to_string();
    assert_eq!(split_frame(&one, &mut HashSet::new()), [one.as_str()], "one token: as it came");
    assert_eq!(split_frame("PONG", &mut HashSet::new()), ["PONG"]);
    assert!(split_frame("[]", &mut HashSet::new()).is_empty(), "an empty array is no frame");
}

/// **The snapshot a subscribe brings is an ARRAY of books: one frame each, the subscribed tokens' marked as the
/// seed once**; a later `book` of the same token is a restatement and carries no mark.
#[test]
fn a_book_array_is_one_frame_per_book_and_the_subscribed_tokens_are_marked_once() {
    let book =
        |asset: &str| json!({"event_type": "book", "asset_id": asset, "bids": [], "asks": []});
    let array = Value::Array(vec![book("1"), book("2")]).to_string();
    let mut seeds: HashSet<String> = ["1".to_string()].into();
    let split = parsed(&split_frame(&array, &mut seeds));
    assert_eq!(split.len(), 2);
    assert_eq!(split[0][SEED_MARK], true, "token 1 was subscribed: its book is its seed");
    assert!(split[1].get(SEED_MARK).is_none(), "token 2 was not");
    assert!(seeds.is_empty());
    let again = parsed(&split_frame(&book("1").to_string(), &mut seeds));
    assert!(again[0].get(SEED_MARK).is_none(), "a restatement is no seed");
}

/// A socket double: what was sent, and the frames it reads.
#[derive(Default)]
struct Wire {
    sent: Arc<Mutex<Vec<String>>>,
    inbox: VecDeque<String>,
}

impl WebsocketSessionMarketStream for Wire {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        self.inbox.pop_front().ok_or(WebsocketSessionUserError::Timeout)
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        self.sent.lock().unwrap().push(s.to_string());
        Ok(())
    }
}

/// **The venue's two subscribe forms, on one session**: the first subscribe goes out as the `market` subscription,
/// every later one and every unsubscribe as the engine wrote it (`operation`), the keepalive as it is; each subscribed
/// token's next book is its seed, an unsubscribed one's is not.
#[test]
fn a_sessions_first_subscribe_is_the_market_form_and_the_rest_the_operation_form() {
    let bus = bus();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let book = |asset: &str| json!({"event_type": "book", "asset_id": asset}).to_string();
    let wire = Wire {
        sent: Arc::clone(&sent),
        inbox: [book("1"), book("2"), book("3")].into_iter().collect(),
    };
    let mut session = WebsocketSessionMarketStreamSplit::new(wire);
    for message in [
        bus.subscribe_frame(&["1", "2"], 1),
        super::PING_PAYLOAD.to_string(),
        bus.subscribe_frame(&["3"], 2),
        bus.unsubscribe_frame(&["2"], 3),
    ] {
        session.send_text(&message).expect("sent");
    }
    assert_eq!(
        *sent.lock().unwrap(),
        [
            r#"{"assets_ids":["1","2"],"type":"market"}"#,
            "PING",
            r#"{"assets_ids":["3"],"operation":"subscribe"}"#,
            r#"{"assets_ids":["2"],"operation":"unsubscribe"}"#,
        ]
    );
    let seeds: Vec<bool> = (0..3)
        .map(|_| session.read_frame().expect("a frame"))
        .map(|f| serde_json::from_str::<Value>(&f).unwrap().get(SEED_MARK).is_some())
        .collect();
    assert_eq!(seeds, [true, false, true], "token 2 left before its book came");
}

/// **The reader names a frame by its own token**: a book, a print or a tick change by `asset_id`, a `price_change`
/// by its entry's; the `PONG` is the connection's own, and a frame that names no token is no stream's.
#[test]
fn a_frame_is_named_by_its_own_token() {
    let bus = bus();
    let named = |frame: Value| match bus.frame_stream(&frame.to_string()) {
        DataClientBusFrame::Stream(name) => Some(name.into_owned()),
        DataClientBusFrame::Unnamed => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(named(json!({"event_type": "book", "asset_id": "11"})), Some("11".into()));
    assert_eq!(
        named(json!({"event_type": "last_trade_price", "asset_id": "12"})),
        Some("12".into())
    );
    assert_eq!(
        named(json!({"event_type": "tick_size_change", "asset_id": "13"})),
        Some("13".into())
    );
    let change = json!({"event_type": "price_change", "price_changes": [{"asset_id": "14"}]});
    assert_eq!(named(change), Some("14".into()));
    assert_eq!(named(json!({"event_type": "new_market"})), None);
    assert_eq!(bus.frame_stream("PONG"), DataClientBusFrame::Control);
}

/// **A token's three classes ride three routes under its one name; the book and the pump's shallow book are ONE
/// stream; a symbol that is no token id, a bars and a mark stream are refused in words.**
#[test]
fn a_tokens_classes_ride_their_own_routes_and_a_non_token_is_refused() {
    let bus = bus();
    let token = Symbol::new("111");
    let wire = |stream| bus.wire(&stream).expect("routed");
    let (book, shallow) =
        (wire(DataClientBusStream::Book(token)), wire(DataClientBusStream::ShallowBook(token)));
    let (top, trades) =
        (wire(DataClientBusStream::Top(token)), wire(DataClientBusStream::Trades(token)));
    assert_eq!(book, shallow);
    assert_eq!(book.route, ROUTE_BOOK);
    assert!(book.route != top.route && top.route != trades.route && book.route != trades.route);
    assert!([&book, &top, &trades].iter().all(|w| w.name == "111"));
    let refused =
        bus.wire(&DataClientBusStream::Book(Symbol::new("BTCUSDT"))).expect_err("no token");
    assert_eq!(refused.declared_id(), Some("polymarket.feed.not_a_token"), "{refused}");
    let minute = BarInterval::from_word("1m").expect("1m");
    assert!(bus.wire(&DataClientBusStream::Bars(token, minute)).is_err());
    assert!(bus.wire(&DataClientBusStream::Mark(token)).is_err());
}

/// **A book lane's grid is the token's read tick, and a token whose tick cannot be read is refused**, never handed a
/// guessed grid (owner, 2026-11-13).
#[test]
fn a_book_lanes_grid_is_the_read_tick_and_no_tick_is_a_refusal() {
    let read = bus().with_tick_read(|token| (token.word() == "111").then_some(0.001));
    assert_eq!(read.book_grid(Symbol::new("111")), Ok(Some(0.001)));
    let refused = read.book_grid(Symbol::new("222")).expect_err("no tick");
    assert_eq!(refused.declared_id(), Some("polymarket.feed.no_tick"), "{refused}");
}

/// **A top and a trades stream say their drops and are `Live` at their first frame back; the trades also age; a
/// book's voice is the engine's.**
#[test]
fn a_top_and_a_trades_stream_say_their_drops_and_are_live_at_their_first_frame() {
    let bus = bus();
    let token = Symbol::new("111");
    let top = bus.voice(&DataClientBusStream::Top(token));
    assert!(top.gaps && top.live_at_frame && top.freshness.is_none(), "{top:?}");
    let trades = bus.voice(&DataClientBusStream::Trades(token));
    assert!(trades.gaps && trades.live_at_frame, "{trades:?}");
    assert_eq!(trades.freshness, Some(FRESHNESS_THRESHOLD_TRADES));
    assert_eq!(bus.voice(&DataClientBusStream::Book(token)), Default::default());
    assert!(!bus.timed_reseed(&DataClientBusStream::Book(token)), "a book is no timer's");
}

/// **`venue.polymarket.ws_tokens_per_socket` sets another number, or none**: an unset, zero or unreadable row leaves
/// the engine row's.
#[test]
fn the_tokens_a_connection_are_the_declared_field_or_none() {
    let from = |v: Option<&str>| {
        tokens_per_socket(|f| if *f == WS_TOKENS_PER_SOCKET { v.map(str::to_string) } else { None })
    };
    assert_eq!(from(None), None);
    assert_eq!(from(Some("200")), Some(200));
    assert_eq!(from(Some("0")), None, "zero keeps the row's number");
    assert_eq!(from(Some("many")), None);
}

/// **The feed dials its `venue_url` rows** (the market channel is the row plus `/ws/market`), and a venue with no rows
/// builds no feed at all; capture is off unless asked.
#[test]
fn the_feed_dials_its_rows_and_refuses_without_them() {
    let seed = VenueUrls::seed("polymarket");
    let bus = bus();
    assert_eq!(Ok(bus.dial_url(ROUTE_BOOK, &[])), crate::config::market_websocket_url(&seed));
    assert!(bus.raw_tap.is_none(), "`new` captures nothing");
    assert!(PolymarketBus::new(&VenueUrls::default()).is_err());
}

/// Capture on spawns the tap's writer, which goes with the bus, joined.
#[test]
fn with_raw_capture_spawns_the_tap_and_lets_it_go_with_the_bus() {
    let dir = tempfile::tempdir().unwrap();
    let config = super::RawCaptureConfig { dir: dir.path().to_path_buf(), channel_cap: 16 };
    let bus = bus().with_raw_capture(config).expect("the writer");
    assert!(bus.raw_tap.is_some());
    drop(bus);
}
