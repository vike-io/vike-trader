//! Aster's delta on the one market-data engine: its rows at their tier, its streams' routes, its seeds, its perp naming
//! and its default-OFF mark stream. What every venue's engine does (placement, routing, the books, the seed gate, the
//! warm-ups) is the engine's own suite (`crates/vike-bridge-core/src/data_client/bus/engine_tests.rs`).

use std::time::Duration;

use vike_binance::family::feed::bus::{FamilyBus, FamilyBusVenue};
use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{DataClientBusStream, DataClientBusVenue};
use vike_bridge_core::market_feed_pins;
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, Symbol};
use vike_model::AccountTier;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_urls::VenueUrls;

use super::{AsterBus, MARK_STREAM_DEFAULT_ON};
use crate::transport::urls::seeded::mainnet;
use crate::transport::urls::{AsterUrls, VENUE};

fn live() -> FamilyBus<AsterBus> {
    FamilyBus(
        AsterBus::new(&VenueUrls::seed(VENUE.word()), AccountTier::Live).expect("the seed answers"),
    )
}

/// The URL a connection carrying `stream` alone dials.
fn dialled(stream: DataClientBusStream) -> String {
    let bus = live();
    let wire = bus.wire(&stream).expect("aster routes the stream");
    bus.dial_url(&wire.route, &[&wire.name])
}

/// The venue half reads the rows' `data` plane at the tier it is given ([`AsterUrls::data`]), resolved once at
/// construction. A table that cannot answer builds no engine.
#[test]
fn the_feed_resolves_the_data_rows_at_its_tier_once() {
    let seed = VenueUrls::seed(VENUE.word());
    let demo = AsterBus::new(&seed, AccountTier::Demo).unwrap();
    assert_eq!(demo.urls, AsterUrls::data(&seed, AccountTier::Demo).unwrap());
    assert_eq!(live().0.urls, mainnet());
    assert!(AsterBus::new(&VenueUrls::default(), AccountTier::Live).is_err());
}

/// Every stream dials its book's own host on aster's one path (no class segment), the `.P` split asked of aster: a
/// perp's on the futures host, a spot symbol's on the spot host, its trades on `@aggTrade`.
#[test]
fn every_stream_dials_its_books_host() {
    let perp = Symbol::new("BTCUSDT.P");
    let interval = BarInterval::from_word("1m").expect("1m");
    for (stream, url) in [
        (
            DataClientBusStream::Bars(perp, interval),
            "wss://fstream.asterdex.com/stream?streams=btcusdt@kline_1m",
        ),
        (
            DataClientBusStream::Book(perp),
            "wss://fstream.asterdex.com/stream?streams=btcusdt@depth@100ms",
        ),
        (
            DataClientBusStream::Top(perp),
            "wss://fstream.asterdex.com/stream?streams=btcusdt@bookTicker",
        ),
        (
            DataClientBusStream::Trades(perp),
            "wss://fstream.asterdex.com/stream?streams=btcusdt@aggTrade",
        ),
        (
            DataClientBusStream::Book(Symbol::new("BTCUSDT")),
            "wss://sstream.asterdex.com/stream?streams=btcusdt@depth@100ms",
        ),
        // The pump's shallow book is the family's top-20 snapshot stream.
        (
            DataClientBusStream::ShallowBook(perp),
            "wss://fstream.asterdex.com/stream?streams=btcusdt@depth20@100ms",
        ),
    ] {
        assert_eq!(dialled(stream), url, "{stream:?}");
    }
}

/// A seed spends its own host's pool: `fapi` (2,400 a minute) for a perp, `sapi` (6,000) for spot, 20 each.
#[test]
fn a_seed_spends_its_hosts_pool() {
    let cost = |symbol| live().seed_cost(&DataClientBusStream::Book(Symbol::new(symbol)));
    let perp = cost("BTCUSDT.P");
    assert_eq!(
        (perp.pool, perp.market, perp.weight),
        ("aster-fapi", VenueRateLimitsMarket::Perp, 20)
    );
    let spot = cost("BTCUSDT");
    assert_eq!(
        (spot.pool, spot.market, spot.weight),
        ("aster-sapi", VenueRateLimitsMarket::Spot, 20)
    );
}

/// Every connection sends [`super::KEEPALIVE`] at the cadence aster's pump row declares (the idle-limit audit of
/// 2026-11-22: the perp host cuts a client silent for 240 s), and the venue's answer, as measured on a quiet socket, is
/// the connection's own frame, no stream's data.
#[test]
fn every_connection_keeps_talking_and_the_answer_is_no_data() {
    use vike_bridge_core::data_client::bus::engine::DataClientBusFrame;
    use vike_bridge_core::websocket_session::spec::row;
    assert_eq!(row(VENUE.word()).keepalive_every, Some(Duration::from_secs(60)));
    for class in MarketDataClass::ALL {
        let opts = live().session(class, "wss://fstream.asterdex.com");
        assert_eq!(opts.keepalive.map(|k| k.payload), Some(super::KEEPALIVE), "{class:?}");
        assert!(opts.notice.is_none(), "aster's streams document no announced close");
    }
    assert_eq!(<AsterBus as FamilyBusVenue>::KEEPALIVE, Some(super::KEEPALIVE));
    let answer = r#"{"id":1,"result":["layerusdt@aggTrade"]}"#;
    assert_eq!(live().frame_stream(answer), DataClientBusFrame::Control);
}

/// The pairing PREDICATE (mark-slot semantics, W2-T4): only a `.P` perp pairs a mark stream (the client adds the
/// venue's `mark_streams` row). Spot has no venue mark price at all.
#[test]
fn only_perps_pair_a_mark_stream() {
    assert!(live().pairs_mark("BTCUSDT.P"));
    assert!(!live().pairs_mark("BTCUSDT"), "spot has no mark price");
}

/// The default this feed runs and the one `config show` prints are ONE fact: the charter constant is
/// `venue.aster.mark_streams`'s declared default — OFF, because Aster's mark wire is unverified.
#[test]
fn the_charter_default_is_the_declared_fields() {
    market_feed_pins::charter_default_is_declared("aster", MARK_STREAM_DEFAULT_ON);
    assert_eq!(
        <FamilyBus<AsterBus> as DataClientBusClientVenue>::MARK_STREAMS_DEFAULT_ON,
        MARK_STREAM_DEFAULT_ON
    );
}

/// **Aster's mark stream states the funding rate the way binance's does, OFFLINE only**: its `@markPrice@1s` frame
/// (documented field for field as binance's: `p`, `r`, `T`) reaches the funding verb through the family decoder. The
/// frame is the documented shape with illustrative values: aster is never connected from a test (its passes are
/// MAINNET).
#[test]
fn an_aster_mark_frame_states_its_funding_rate_through_the_family_decoder() {
    let frame = r#"{"e":"markPriceUpdate","E":1794153563000,"s":"BTCUSDT","p":"76020.10000000","i":"76031.20000000","P":"76030.90000000","r":"0.00010000","T":1794153600000}"#;
    let m = vike_binance::family::feed::decode_mark_frame(frame)
        .expect("well-formed")
        .expect("a mark frame");
    let f = m.funding_rate("BTCUSDT.P").expect("the frame states a funding rate");
    assert_eq!(
        (f.rate, f.next_timestamp, f.symbol.as_str()),
        (0.0001, Some(1_794_153_600_000), "BTCUSDT.P")
    );
}

/// The depth knobs aster's books run with, as literals. Aster has no depth constants of its own: the family's books
/// read binance's block of `venue_timings`, so BOTH of its rows (spot and perp) must declare exactly those (their
/// `why`s are aster's own).
#[test]
fn both_aster_rows_declare_the_depth_knobs_the_engine_runs() {
    use vike_venues::venue_timings::{ASTER_PERP, ASTER_SPOT};
    for (who, row) in [("aster spot", ASTER_SPOT), ("aster perp", ASTER_PERP)] {
        let depth = row.depth();
        assert_eq!(depth.idle_threshold(), Duration::from_secs(30), "{who}: dead-socket watchdog");
        assert_eq!(depth.freshness_threshold(), Duration::from_secs(120), "{who}");
        assert_eq!(depth.reseed_interval(), Duration::from_secs(300), "{who}");
        assert_eq!(depth.backoff(), Duration::from_secs(3), "{who}");
    }
}

// ---- the bars fill, on the engine over a fake socket and a loopback REST -------------------------------------------

/// A klines page of `bars` as the family's REST spells one. Aster has no recorded page: the rows are the shared
/// fixture's three BTCUSDT minutes (`vike_bridge_core::kline_fixture`) in the row shape binance's recorded page has.
fn klines_page(bars: &[Bar]) -> String {
    let row = |b: &Bar| {
        format!(
            r#"[{},"{}","{}","{}","{}","{}",{},"0",0,"0","0","0"]"#,
            b.timestamp,
            b.open,
            b.high,
            b.low,
            b.close,
            b.volume,
            b.timestamp + 59_999
        )
    };
    format!("[{}]", bars.iter().map(row).collect::<Vec<_>>().join(","))
}

/// The stream's `@kline_1m` push of `bar`, closed (`x`) or still forming: the family's frame.
fn kline_push(bar: &Bar, closed: bool) -> String {
    format!(
        r#"{{"stream":"btcusdt@kline_1m","data":{{"e":"kline","E":{end},"s":"BTCUSDT","k":{{"t":{open},"T":{end},"s":"BTCUSDT","i":"1m","o":"{o}","c":"{c}","h":"{h}","l":"{l}","v":"{v}","x":{closed}}}}}}}"#,
        open = bar.timestamp,
        end = bar.timestamp + 59_999,
        o = bar.open,
        h = bar.high,
        l = bar.low,
        c = bar.close,
        v = bar.volume,
    )
}

/// **A drop that loses a close is filled before the next live close** (`FILLS_BARS`, decision 0344), through aster's
/// own venue half, OFFLINE: the engine over a fake socket, both REST bases a loopback (aster is never connected from a
/// test: its hosts are MAINNET). The lane warms up in minute 1 (minute 0 seeded, minute 1 forming); the socket drops
/// and is back in minute 2; the fill, ONE klines request, hands minute 1 (the page's third row still forms by the
/// engine's clock: the stream's own to close); the stream then closes minute 2. Red before the family's flip: no
/// second request, and minute 1 is never handed.
#[test]
fn a_drop_is_filled_before_the_next_live_close() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    use vike_bridge_core::data_client::bus::client::DataClientBusClient;
    use vike_bridge_core::data_client::bus::engine::{DataClientBusEngine, row_for_tests};
    use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
    use vike_data::{DataClient, DataClientSink, RecordingSink, SinkCall};

    let minutes = vike_bridge_core::kline_fixture::btcusdt_1m_bars();
    // The warm-up's page ends at minute 1, the fill's at minute 2.
    let pages = vec![(200, klines_page(&minutes[..2])), (200, klines_page(&minutes))];
    let [m0, m1, m2]: [Bar; 3] = minutes.try_into().expect("three minutes");
    let (rest, asked) = vike_log::loopback::serve_replies("", pages);
    let rest = vike_binance::family::static_url(&rest);
    let urls = AsterUrls { fapi_rest: rest, sapi_rest: rest, ..mainnet() };

    let clock = Arc::new(AtomicI64::new(m1.timestamp + 30_000));
    let now = Arc::clone(&clock);
    let wire = FakeWire::new();
    let engine = DataClientBusEngine::with_dial(
        FamilyBus(AsterBus { urls }),
        row_for_tests("aster", 50),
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
    socket.push(&kline_push(&m2, false));
    wait_until("minute 2 forming", || wrote_last("forming", &m2));
    // The stream closes minute 2.
    clock.store(m2.timestamp + 61_000, Ordering::SeqCst);
    socket.push(&kline_push(&m2, true));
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
