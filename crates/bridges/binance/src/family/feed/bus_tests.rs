//! The family's grammar on the engine, through binance's delta: the frame reader, the in-place messages, the decoders
//! per class and the fold of one diff into every grid's book.

use vike_bridge_core::data_client::bus::engine::{
    DataClientBusFrame, DataClientBusStream, DataClientBusVenue,
};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{L2Book, L2BookLevel, Symbol};

use super::*;
use crate::feed::BinanceBus;

fn bus() -> FamilyBus<BinanceBus> {
    crate::instrument::names::kept_list_for_tests();
    FamilyBus(
        BinanceBus::new(&vike_venues::venue_urls::VenueUrls::seed("binance"))
            .expect("the seed rows"),
    )
}

/// Every event `frame` decodes to on `stream`, with its sequence.
fn decoded(stream: DataClientBusStream, frame: &str) -> Vec<(DataClientEvent, u64)> {
    let mut out = Vec::new();
    bus().decode(&stream, &mut None, frame, &mut |event, seq| out.push((event, seq)));
    out
}

/// A combined frame names its own stream first; a request's answer (a subscribe ack, aster's keepalive answer) is the
/// connection's; a raw event names no stream and is never routed.
#[test]
fn a_frame_names_its_own_stream() {
    let bus = bus();
    assert_eq!(
        bus.frame_stream(r#"{"stream":"btcusdt@depth@100ms","data":{"e":"depthUpdate"}}"#),
        DataClientBusFrame::Stream("btcusdt@depth@100ms".into())
    );
    assert_eq!(bus.frame_stream(r#"{"result":null,"id":3}"#), DataClientBusFrame::Control);
    assert_eq!(
        bus.frame_stream(r#"{"id":1,"result":["btcusdt@kline_1m"]}"#),
        DataClientBusFrame::Control
    );
    assert_eq!(
        bus.frame_stream(r#"{"e":"depthUpdate","s":"BTCUSDT"}"#),
        DataClientBusFrame::Unnamed
    );
    assert_eq!(combined_data(r#"{"stream":"a","data":{"e":"x"}}"#), Some(r#"{"e":"x"}"#));
    assert_eq!(combined_data(r#"{"e":"x"}"#), None);
}

/// The in-place messages are the venue's documented `SUBSCRIBE`/`UNSUBSCRIBE`, and a dial carries its streams in its
/// URL.
#[test]
fn the_in_place_messages_and_the_dial() {
    let bus = bus();
    assert_eq!(
        bus.subscribe_frame(&["btcusdt@depth@100ms", "ethusdt@depth@100ms"], 7),
        r#"{"id":7,"method":"SUBSCRIBE","params":["btcusdt@depth@100ms","ethusdt@depth@100ms"]}"#
    );
    assert_eq!(
        bus.unsubscribe_frame(&["btcusdt@trade"], 8),
        r#"{"id":8,"method":"UNSUBSCRIBE","params":["btcusdt@trade"]}"#
    );
    assert_eq!(
        bus.dial_url(
            "wss://fstream.binance.com/public",
            &["btcusdt@bookTicker", "ethusdt@bookTicker"]
        ),
        "wss://fstream.binance.com/public/stream?streams=btcusdt@bookTicker/ethusdt@bookTicker"
    );
}

/// Recorded COIN-M frames (`wss://dstream.binance.com`, 2026-11-08, public): the top of book is a quote, a print is a
/// trade with its own id (the warm-up's splice key), a kline a bar on the book's volume column, a mark its mark and
/// funding under the holder's name.
#[test]
fn each_class_decodes_its_frames() {
    let symbol = Symbol::new("BTCUSD.P");
    let ticker = r#"{"stream":"btcusd_perp@bookTicker","data":{"e":"bookTicker","u":12049811784400,"s":"BTCUSD_PERP","ps":"BTCUSD","b":"75639.9","B":"10562","a":"75640.0","A":"4563","T":1794160196960,"E":1794160196960,"st":2}}"#;
    match decoded(DataClientBusStream::Top(symbol), ticker).as_slice() {
        [(DataClientEvent::Quote(q), 0)] => {
            assert_eq!((q.bid, q.ask, q.bid_size), (75639.9, 75640.0, 10562.0))
        }
        other => panic!("one quote: {other:?}"),
    }
    let trade = r#"{"stream":"btcusd_perp@trade","data":{"e":"trade","E":1794160198677,"T":1794160198676,"s":"BTCUSD_PERP","t":1163308152,"p":"75640.0","q":"18","X":"MARKET","m":false,"st":2}}"#;
    match decoded(DataClientBusStream::Trades(symbol), trade).as_slice() {
        [(DataClientEvent::Trade(t), 1_163_308_152)] => {
            assert_eq!((t.price, t.size), (75640.0, 18.0))
        }
        other => panic!("one trade with its id: {other:?}"),
    }
    let kline = r#"{"stream":"btcusd_perp@kline_1m","data":{"e":"kline","E":1794160198677,"s":"BTCUSD_PERP","k":{"t":1794160140000,"T":1794160199999,"s":"BTCUSD_PERP","i":"1m","f":1163308136,"L":1163308152,"o":"75640.0","c":"75640.0","h":"75640.0","l":"75639.9","v":"865","n":17,"x":false,"q":"1.14357557","V":"439","Q":"0.58038075","B":"0"}}}"#;
    match decoded(
        DataClientBusStream::Bars(symbol, BarInterval::from_word("1m").expect("1m")),
        kline,
    )
    .as_slice()
    {
        [(DataClientEvent::Bar(k), 0)] => {
            assert_eq!(
                k.bar.volume, 1.14357557,
                "a COIN-M bar's volume is the base asset, the frame's `q`"
            );
            assert!(!k.closed);
        }
        other => panic!("one bar: {other:?}"),
    }
    let mark = r#"{"stream":"btcusdt@markPrice@1s","data":{"e":"markPriceUpdate","E":1794153563000,"s":"BTCUSDT","p":"76034.80000000","i":"76071.80847826","P":"76071.14700806","r":"0.00003420","T":1794153600000}}"#;
    match decoded(DataClientBusStream::Mark(Symbol::new("BTCUSDT.P")), mark).as_slice() {
        [(DataClientEvent::Mark(m), 0), (DataClientEvent::Funding(f), 0)] => {
            assert_eq!(m.px, 76034.8);
            assert_eq!(f.symbol, "BTCUSDT.P", "the funding is filed under the holder's name");
        }
        other => panic!("a mark and its funding: {other:?}"),
    }
    assert!(decoded(DataClientBusStream::Top(symbol), "not json").is_empty());
}

/// **One diff, every grid**: a diff read once folds into the book of each grid a holder asked for (the pump's tick and
/// the DOM's inferred one), judged by the first; a gap folds into none.
#[test]
fn one_diff_folds_into_every_grid() {
    let diffs = [
        r#"{"stream":"btcusd_perp@depth@100ms","data":{"e":"depthUpdate","E":1794160399159,"T":1794160399147,"s":"BTCUSD_PERP","ps":"BTCUSD","U":12049824271678,"u":12049824276516,"pu":12049824269360,"b":[["68069.5","2"],["75629.2","2"],["75629.6","0"]],"a":[],"st":2}}"#,
        r#"{"stream":"btcusd_perp@depth@100ms","data":{"e":"depthUpdate","E":1794160399271,"T":1794160399267,"s":"BTCUSD_PERP","ps":"BTCUSD","U":12049824277873,"u":12049824282449,"pu":12049824276516,"b":[["68069.5","2"],["75254.6","1"],["75620.3","219"],["75630.6","182"],["75632.8","1189"]],"a":[],"st":2}}"#,
    ];
    let (mut fine, mut coarse) = (L2Book::new(0.1), L2Book::new(1.0));
    for book in [&mut fine, &mut coarse] {
        book.apply_snapshot(12049824271678, &[], &[]);
    }
    for diff in diffs {
        assert_eq!(
            bus().fold(diff, &mut [&mut fine, &mut coarse]),
            WebsocketSessionDepthOperation::Updated(0)
        );
    }
    assert_eq!((fine.last_sequence, coarse.last_sequence), (12049824282449, 12049824282449));
    assert_eq!(fine.best_bid(), Some(L2BookLevel::new(75632.8, 1189.0)));
    assert!(coarse.best_bid().is_some(), "the coarse grid folded the same diffs");
    // A diff whose `pu` names a frame this book never saw is a gap, folded into neither.
    let gap = r#"{"stream":"btcusd_perp@depth@100ms","data":{"e":"depthUpdate","E":1,"T":1,"s":"BTCUSD_PERP","U":12049824299999,"u":12049824300000,"pu":12049824290000,"b":[["1","1"]],"a":[],"st":2}}"#;
    assert_eq!(bus().fold(gap, &mut [&mut fine, &mut coarse]), WebsocketSessionDepthOperation::Gap);
    assert_eq!((fine.last_sequence, coarse.last_sequence), (12049824282449, 12049824282449));
}

/// **The pump's book is the venue's top-20 snapshot** (`@depth20@100ms`, the socket-per-venue spec's question 3): each frame is the
/// whole book, so it seeds itself. Spot states the REST snapshot's shape (`lastUpdateId`, `bids`, `asks`); USDⓈ-M,
/// COIN-M and aster the diff's (`u`, `b`, `a`, the event time `E`). A `@depth@100ms` diff is never read as a whole book,
/// and a malformed frame replaces nothing. The frames are the venues' documented examples (the Partial Book Depth
/// Streams pages), not captures: no live socket is opened here.
#[test]
fn the_shallow_book_is_the_venues_top_20_snapshot() {
    let bus = bus();
    let perp = Symbol::new("BTCUSDT.P");
    assert!(bus.book_snapshot_stream(&DataClientBusStream::ShallowBook(perp)));
    assert!(
        !bus.book_snapshot_stream(&DataClientBusStream::Book(perp)),
        "the DOM's book seeds by REST"
    );
    let level = L2BookLevel::new;
    let spot = r#"{"stream":"btcusdt@depth20@100ms","data":{"lastUpdateId":160,"bids":[["0.0024","10"],["0.0023","5"]],"asks":[["0.0026","100"]]}}"#;
    assert_eq!(
        bus.book_snapshot(spot),
        Some(((160, vec![level(0.0024, 10.0), level(0.0023, 5.0)], vec![level(0.0026, 100.0)]), 0))
    );
    let futures = r#"{"stream":"btcusdt@depth20@100ms","data":{"e":"depthUpdate","E":1571889248277,"T":1571889248276,"s":"BTCUSDT","U":390497796,"u":390497878,"pu":390497794,"b":[["7403.89","0.002"],["7403.90","3.906"]],"a":[["7405.96","3.340"],["7406.63","4.525"]]}}"#;
    assert_eq!(
        bus.book_snapshot(futures),
        Some((
            (
                390497878,
                vec![level(7403.89, 0.002), level(7403.9, 3.906)],
                vec![level(7405.96, 3.34), level(7406.63, 4.525)]
            ),
            1571889248277
        ))
    );
    // The diff stream's frame of the same shape is a diff to fold, never a whole book.
    assert_eq!(bus.book_snapshot(&futures.replace("@depth20@100ms", "@depth@100ms")), None);
    for malformed in [
        "not json",
        // no sequence
        r#"{"stream":"btcusdt@depth20@100ms","data":{"bids":[],"asks":[]}}"#,
        // a level that is no pair of decimals
        r#"{"stream":"btcusdt@depth20@100ms","data":{"u":7,"b":[["x","1"]],"a":[]}}"#,
        // a side that is no list
        r#"{"stream":"btcusdt@depth20@100ms","data":{"u":7,"b":"none","a":[]}}"#,
        // a side missing
        r#"{"stream":"btcusdt@depth20@100ms","data":{"lastUpdateId":7,"bids":[]}}"#,
    ] {
        assert_eq!(bus.book_snapshot(malformed), None, "{malformed}");
    }
}

// ---- the bars fill, on the engine over a fake socket and a loopback REST -------------------------------------------

/// The recorded klines page (`GET /api/v3/klines`): three BTCUSDT minutes, the oldest first.
const KLINES: &str = include_str!("../../../tests/fixtures/binance_klines_btcusdt_1m.json");

/// The stream's `@kline_1m` push of the recorded page's `row`: the same numbers, closed (`x`) or still forming.
fn kline_push(row: &serde_json::Value, closed: bool) -> String {
    let text = |i: usize| row[i].as_str().unwrap_or_default();
    format!(
        r#"{{"stream":"btcusdt@kline_1m","data":{{"e":"kline","E":{end},"s":"BTCUSDT","k":{{"t":{open},"T":{end},"s":"BTCUSDT","i":"1m","o":"{o}","c":"{c}","h":"{h}","l":"{l}","v":"{v}","x":{closed},"q":"{q}"}}}}}}"#,
        open = row[0],
        end = row[6],
        o = text(1),
        h = text(2),
        l = text(3),
        c = text(4),
        v = text(5),
        q = text(7),
    )
}

/// **A drop that loses a close is filled before the next live close** (`FILLS_BARS`, decision 0344), through binance's
/// real venue half: the engine over a fake socket, the klines host a loopback REST answering the recorded page. The
/// lane warms up in minute 1 (minute 0 seeded, minute 1 forming); the socket drops and is back in minute 2; the fill,
/// ONE klines request, hands minute 1 (the page's third row still forms by the engine's clock: the stream's own to
/// close); the stream then closes minute 2. Red before the flip: no second request, and minute 1 is never handed.
#[test]
fn a_drop_is_filled_before_the_next_live_close() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use vike_bridge_core::data_client::bus::client::DataClientBusClient;
    use vike_bridge_core::data_client::bus::engine::{DataClientBusEngine, row_for_tests};
    use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
    use vike_data::{DataClient, DataClientSink, RecordingSink, SinkCall};
    use vike_marketdata::Bar;
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VENUE_URL_SEED, VenueUrls};

    crate::instrument::names::kept_list_for_tests();
    let rows: Vec<serde_json::Value> = serde_json::from_str(KLINES).expect("the recorded page");
    let [m0, m1, m2]: [Bar; 3] =
        vike_bridge_core::kline_fixture::btcusdt_1m_bars().try_into().expect("three minutes");
    // The warm-up's page ends at minute 1, the fill's is the whole recorded one.
    let warm = serde_json::to_string(&rows[..2]).expect("JSON");
    let (rest, asked) =
        vike_log::loopback::serve_replies("", vec![(200, warm), (200, KLINES.to_string())]);
    let history = (
        "binance",
        UrlType::Live,
        UrlChannel::History,
        UrlProtocol::Rest,
        "spot",
        crate::family::static_url(&rest),
    );
    let seed =
        VENUE_URL_SEED.iter().map(|s| (s.venue, s.ty, s.channel, s.protocol, s.product, s.url));
    let urls = VenueUrls::from_rows("binance", seed.chain([history]));

    let clock = Arc::new(AtomicI64::new(m1.timestamp + 30_000));
    let now = Arc::clone(&clock);
    let wire = FakeWire::new();
    let engine = DataClientBusEngine::with_dial(
        FamilyBus(BinanceBus::new(&urls).expect("the rows")),
        row_for_tests("binance", 50),
        wire.dial(),
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves the row");
    let sink = Arc::new(RecordingSink::default());
    let mut client = DataClientBusClient::new(
        Arc::new(engine),
        Arc::clone(&sink) as Arc<dyn DataClientSink>,
        || {},
    );
    let minute = BarInterval::from_word("1m").expect("1m");
    client.subscribe_bars(Symbol::new("BTCUSDT"), minute).expect("the bars lane");

    // What the lane wrote of its bars, in order.
    let bars = || -> Vec<(&'static str, Vec<Bar>)> {
        sink.recorded()
            .into_iter()
            .filter_map(|call| match call {
                SinkCall::SeedBars { bars, .. } => Some(("seed", bars)),
                SinkCall::FillBars { bars, .. } => Some(("fill", bars)),
                SinkCall::FormingBar { bar, .. } => Some(("forming", vec![bar])),
                SinkCall::CloseBar { bar, .. } => Some(("close", vec![bar])),
                _ => None,
            })
            .collect()
    };
    let wrote_last = |what: &str, bar: &Bar| {
        bars().last().is_some_and(|(said, bars)| *said == what && bars == std::slice::from_ref(bar))
    };

    wait_until("the warm-up's seed", || wrote_last("forming", &m1));
    // The socket drops in minute 1 and is back in minute 2: minute 1's close is lost.
    wire.conns()[0].reset();
    clock.store(m2.timestamp + 30_000, Ordering::SeqCst);
    wait_until("the reconnect", || wire.conns().len() == 2);
    let socket = Arc::clone(&wire.conns()[1]);
    socket.push(&kline_push(&rows[2], false));
    wait_until("minute 2 forming", || wrote_last("forming", &m2));
    // The stream closes minute 2.
    clock.store(m2.timestamp + 61_000, Ordering::SeqCst);
    socket.push(&kline_push(&rows[2], true));
    wait_until("minute 2's close", || wrote_last("close", &m2));

    assert_eq!(
        bars(),
        [
            ("seed", vec![m0]),
            ("forming", vec![m1.clone()]),
            ("fill", vec![m1]),
            ("forming", vec![m2.clone()]),
            ("close", vec![m2]),
        ],
        "the fill hands the minute the drop lost, once, before the stream's next close"
    );
    let asked = asked.lock().expect("the request log").len();
    assert_eq!(asked, 2, "one klines request warms the lane up, one fills it");
}
