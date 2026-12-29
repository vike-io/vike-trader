use super::*;
use std::assert_matches;
use std::time::Duration;
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusEngine, DataClientBusHolder, DataClientBusHolderEvent, DataClientBusLease,
};
use vike_bridge_core::data_client::bus::seed::DataClientBusPriority;
use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
use vike_bridge_core::market_feed_pins;
use vike_data::{DataClient, DataClientError};

// The shared capturing sink (testing-arch Phase 4d) — replaces the inline formatted-string
// RecordingSink copy that used to live here (same canonical `calls()` line forms).
use vike_data::RecordingSink;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;

/// The venue half on `network`'s rows of the release's seed (`VENUE_URL_SEED`).
fn on(network: VenueNetwork) -> HyperliquidBus {
    let seed = vike_venues::venue_urls::VenueUrls::seed(crate::transport::consts::VENUE.word());
    HyperliquidBus::new(network, &seed).expect("the seed rows")
}

/// The venue half on `network`'s seed rows with [`test_symbology`] loaded: every stream resolves its user name at
/// once, and a per-IP budget of its own (the network's process-wide one is the exec side's too).
fn loaded(network: VenueNetwork) -> HyperliquidBus {
    HyperliquidBus {
        budget: Arc::default(),
        ..on(network).with_symbology(Arc::new(test_symbology()))
    }
}

/// An engine over `bus` at `n`, on a fake wire.
fn engine(
    bus: HyperliquidBus,
    n: usize,
) -> (Arc<DataClientBusEngine<HyperliquidBus>>, Arc<FakeWire>) {
    let wire = FakeWire::new();
    let engine = DataClientBusEngine::with_dial(
        bus,
        engine_row_for_tests(n),
        wire.dial(),
        Arc::new(vike_model::now_ms),
    )
    .expect("the engine serves hyperliquid's row");
    (Arc::new(engine), wire)
}

/// What one holder heard: each quote's bid.
#[derive(Default)]
struct Heard(Mutex<Vec<f64>>);

impl DataClientBusHolder for Heard {
    fn event(&self, _stream: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        if let DataClientBusHolderEvent::Data(DataClientEvent::Quote(q), _) = event {
            self.0.lock().unwrap().push(q.bid);
        }
    }
}

fn hold(
    engine: &DataClientBusEngine<HyperliquidBus>,
    stream: DataClientBusStream,
    holder: &Arc<Heard>,
) -> Result<DataClientBusLease, DataClientError> {
    engine.hold(
        stream,
        Arc::clone(holder) as Arc<dyn DataClientBusHolder>,
        None,
        DataClientBusPriority::Other,
    )
}

/// One frame of `stream` through the venue's decoder with `state`: the events it lands.
fn decode(
    stream: &DataClientBusStream,
    state: &mut DataClientBusDecoder,
    frame: &str,
) -> Vec<DataClientEvent> {
    let mut events = Vec::new();
    loaded(VenueNetwork::Mainnet).decode(stream, state, frame, &mut |event, _| events.push(event));
    events
}

/// A `candle` frame of BTC's 1m candle opening at `t`, closing at `c`.
fn candle(t: i64, c: &str) -> String {
    format!(
        r#"{{"channel":"candle","data":{{"t":{t},"T":{},"s":"BTC","i":"1m","o":"1","h":"9","l":"0.5","c":"{c}","v":"1","n":1}}}}"#,
        t + 59_999
    )
}

fn bars() -> DataClientBusStream {
    DataClientBusStream::Bars(Symbol::new("BTCUSDC.P"), BarInterval::from_word("1m").expect("1m"))
}

/// Every stream's message is the venue's `{"method":…,"subscription":{"type":…,"coin":…}}`, a candle's naming its
/// interval, and its wire name is its type and the user name's coin.
#[test]
fn subscribe_messages_have_the_hl_shape() {
    let bus = loaded(VenueNetwork::Mainnet);
    let parsed = |f: String| serde_json::from_str::<Value>(&f).unwrap();
    let want = |method: &str, kind: &str, coin: &str| serde_json::json!({"method": method, "subscription": {"type": kind, "coin": coin}});
    let symbol = Symbol::new("BTCUSDC.P");
    for (stream, kind) in [
        (DataClientBusStream::Top(symbol), "bbo"),
        (DataClientBusStream::Trades(symbol), "trades"),
        (DataClientBusStream::Book(symbol), "l2Book"),
        (DataClientBusStream::Mark(symbol), "activeAssetCtx"),
    ] {
        let wire = bus.wire(&stream).expect("routed");
        assert_eq!(wire.name, format!("{kind} BTC"));
        assert_eq!(
            parsed(bus.subscribe_frame(&[wire.name.as_str()], 1)),
            want("subscribe", kind, "BTC")
        );
        assert_eq!(
            parsed(bus.unsubscribe_frame(&[wire.name.as_str()], 1)),
            want("unsubscribe", kind, "BTC")
        );
    }
    let candle = bus.wire(&bars()).expect("routed");
    assert_eq!(candle.name, "candle BTC 1m");
    let mut want_candle = want("subscribe", "candle", "BTC");
    want_candle["subscription"]["interval"] = Value::from("1m");
    assert_eq!(parsed(bus.subscribe_frame(&[candle.name.as_str()], 1)), want_candle);
    let spot = bus.wire(&DataClientBusStream::Top(Symbol::new("HYPEUSDC"))).expect("routed");
    assert_eq!(spot.name, "bbo @107", "a spot pair's @-coin");
}

/// **A frame names its own stream by its channel and coin**, read off the text: a subscribe's answer names the
/// subscription, a pong is the connection's, an `error` names the stream it quotes (no gap: decision 0336), and a
/// frame of neither names nothing.
#[test]
fn a_frame_names_its_own_stream() {
    let bus = loaded(VenueNetwork::Mainnet);
    let named = |frame: &str| match bus.frame_stream(frame) {
        DataClientBusFrame::Stream(name) => Some(name.into_owned()),
        _ => None,
    };
    assert_eq!(named(candle(60_000, "2").as_str()).as_deref(), Some("candle BTC 1m"));
    let bbo = r#"{"channel":"bbo","data":{"coin":"@107","time":1,"bbo":[{"px":"10.0","sz":"2","n":1},{"px":"10.5","sz":"3","n":1}]}}"#;
    assert_eq!(named(bbo).as_deref(), Some("bbo @107"));
    let ctx = r#"{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"markPx":"1.0"}}}"#;
    assert_eq!(named(ctx).as_deref(), Some("activeAssetCtx BTC"));
    let book = L2BOOK_MAINNET.lines().next().expect("a recorded push");
    assert_eq!(named(book).as_deref(), Some("l2Book BTC"));
    let answer = r#"{"channel":"subscriptionResponse","data":{"method":"subscribe","subscription":{"type":"candle","coin":"BTC","interval":"1m"}}}"#;
    assert_eq!(named(answer).as_deref(), Some("candle BTC 1m"));
    assert_eq!(bus.frame_stream(r#"{"channel":"pong"}"#), DataClientBusFrame::Control);
    assert_eq!(
        bus.frame_stream(r#"{"channel":"error","data":"Invalid subscription"}"#),
        DataClientBusFrame::Refused("Invalid subscription".to_string())
    );
    // Recorded on the mainnet public socket, 2026-12-20: a subscription already served is no refusal, and a request it
    // cannot serve quotes itself, so the refusal names that one stream (for good: no rate-limit frame was seen).
    let twice =
        r#"{"channel":"error","data":"Already subscribed: {\"type\":\"bbo\",\"coin\":\"BTC\"}"}"#;
    assert_eq!(bus.frame_stream(twice), DataClientBusFrame::Control);
    let unserved = r#"{"channel":"error","data":"Error parsing JSON into valid websocket request: {\"method\": \"subscribe\", \"subscription\": {\"type\": \"candle\", \"coin\": \"BTC\", \"interval\": \"7m\"}}"}"#;
    assert_matches!(
        bus.frame_stream(unserved),
        DataClientBusFrame::RefusedOf { of: DataClientBusRefused::Stream(name), retry: false, .. }
            if name == "candle BTC 7m"
    );
    assert_eq!(bus.frame_stream("not json"), DataClientBusFrame::Unnamed);
}

/// **An EMPTY `trades` history names no coin, and is routed to the trades stream its connection's last
/// `subscriptionResponse` answered** (a never-traded coin's answer); a trades frame with prints is routed by its own
/// coin, and an empty one with no answer before it is the connection's.
#[test]
fn an_empty_trades_history_goes_to_the_stream_its_connection_last_answered() {
    let bus = loaded(VenueNetwork::Mainnet);
    let name = |frame: &str| match bus.frame_stream(frame) {
        DataClientBusFrame::Stream(name) => Some(name.into_owned()),
        _ => None,
    };
    assert_eq!(name(TRADES_ACK).as_deref(), Some("trades BTC"));
    assert_eq!(
        name(trades(&[]).as_str()).as_deref(),
        Some("trades BTC"),
        "the answered stream's history"
    );
    assert_eq!(bus.frame_stream(&trades(&[])), DataClientBusFrame::Control, "no answer before it");
    assert_eq!(name(trades(&[(1, 2)]).as_str()).as_deref(), Some("trades BTC"));
    // Another connection's answer is its own thread's.
    std::thread::spawn(move || {
        let bus = loaded(VenueNetwork::Mainnet);
        assert_eq!(bus.frame_stream(&trades(&[])), DataClientBusFrame::Control);
    })
    .join()
    .unwrap();
}

/// Open-time rollover, with the stream's own cursor: the previous candle is emitted as CLOSED exactly when a
/// strictly-newer open-time arrives; a same-open-time frame is an in-progress forming update; a strictly-older one (a
/// stale replay right after a reconnect) lands nothing.
#[test]
fn candle_rollover_closes_previous_bar_and_a_stale_replay_lands_nothing() {
    let stream = bars();
    let mut state = None;
    assert_matches!(
        &decode(&stream, &mut state, &candle(1000, "10"))[..],
        [DataClientEvent::Bar(_)]
    );
    assert_matches!(
        &decode(&stream, &mut state, &candle(1000, "11"))[..],
        [DataClientEvent::Bar(_)]
    );
    let rolled = decode(&stream, &mut state, &candle(1060, "12"));
    let [DataClientEvent::InferredClose(closed), DataClientEvent::Bar(forming)] = &rolled[..]
    else {
        panic!("{rolled:?}")
    };
    assert_eq!(
        (closed.timestamp, closed.close),
        (1000, 11.0),
        "the close is the bucket's LAST state"
    );
    assert_eq!((forming.bar.timestamp, forming.closed), (1060, false));
    assert!(decode(&stream, &mut state, &candle(1000, "7")).is_empty(), "a stale replay");
    for other in [r#"{"channel":"pong"}"#, "not json", TRADES_ACK] {
        assert!(decode(&stream, &mut state, other).is_empty(), "{other}");
    }
}

/// **A drop's truncated straddling candle is replaced by the venue's stored one** (MOM-6, decision 0344), through the
/// REAL engine, lane and seed worker, on a fake wire and a loopback `/info`. The lane hands minute 0's close live and
/// minute 1 is forming at 20 when the socket drops. It reopens in minute 2, where the stream's cursor closes minute 1
/// from the snapshot it held before the drop (close 20: the rest of the minute was never seen). The fill's ONE
/// `candleSnapshot` (the newest [`FILL_WINDOW_BARS`] `1m` candles of the stream's coin) answers minute 0, the WHOLE
/// minute 1 (close 30) and the forming minute 2: the lane hands minute 1 as the venue stored it, as one fill, drops the
/// truncated close it held behind the fill, and goes on with minute 2. Red while `FILLS_BARS` is `false`: nothing asks.
///
/// ⚠ `SEEDS_BARS` stays `false` beside `FILLS_BARS` (the constants' own docs say why): the lane's first writes here are
/// its live candles, with no seed before them.
#[cfg(feature = "execution")]
#[test]
fn a_drops_truncated_straddling_candle_is_replaced_by_the_stored_one() {
    use std::sync::atomic::{AtomicI64, Ordering};
    use vike_data::SinkCall;
    const MINUTE: i64 = 60_000;
    // The engine's clock at the start: the open of the minute two before the wall clock's. The fill's window ends at
    // the wall clock (`bars_seed` reads it) and the pager drops a row outside its window, so the three stored minutes
    // have to lie behind it.
    let t0 = (vike_model::now_ms() / MINUTE - 2) * MINUTE;
    const { assert!(<HyperliquidBus as DataClientBusClientVenue>::FILLS_BARS) };
    const { assert!(!<HyperliquidBus as DataClientBusClientVenue>::SEEDS_BARS) };

    // The venue's stored candles, in a `candleSnapshot`'s shape (each row a candle frame's `data`), held until the
    // test lets the answer go.
    let stored = |minute: i64, close: &str| {
        let frame: Value = serde_json::from_str(&candle(t0 + minute * MINUTE, close)).unwrap();
        frame["data"].to_string()
    };
    let snapshot = format!("[{},{},{}]", stored(0, "10"), stored(1, "30"), stored(2, "40"));
    let reply = crate::test_support::ok_reply(&snapshot);
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let (rest, asked) = crate::test_support::info_server(move |_| {
        let _ = gate.recv();
        reply
    });

    let clock = Arc::new(AtomicI64::new(t0));
    let now = Arc::clone(&clock);
    let wire = FakeWire::new();
    let engine = DataClientBusEngine::with_dial(
        HyperliquidBus { rest, ..loaded(VenueNetwork::Mainnet) },
        engine_row_for_tests(1),
        wire.dial(),
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves hyperliquid's row");
    let engine = Arc::new(engine);
    let sink = Arc::new(RecordingSink::default());
    let mut feeds = DataClientBusClient::new(Arc::clone(&engine), sink.clone(), || {})
        .with_mark_streams(Some(false));
    let (symbol, minute) = (Symbol::new("BTCUSDC.P"), BarInterval::from_word("1m").expect("1m"));
    feeds.subscribe_bars(symbol, minute).expect("held");
    // The control: a holder of the same stream with no lane hears each close the stream infers, the truncated one too.
    #[derive(Default)]
    struct Inferred(Mutex<Vec<(i64, f64)>>);
    impl DataClientBusHolder for Inferred {
        fn event(&self, _: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
            if let DataClientBusHolderEvent::Data(DataClientEvent::InferredClose(bar), _) = event {
                self.0.lock().unwrap().push((bar.timestamp, bar.close));
            }
        }
    }
    let inferred = Arc::new(Inferred::default());
    let _control = engine
        .hold(
            DataClientBusStream::Bars(symbol, minute),
            Arc::clone(&inferred) as Arc<dyn DataClientBusHolder>,
            None,
            DataClientBusPriority::Other,
        )
        .expect("held");

    // What the lane wrote of its bars, in order: `close m:c`, `fill m:c …`, `forming m:c`.
    let written = || -> Vec<String> {
        let one = |bar: &Bar| format!("{}:{}", (bar.timestamp - t0) / MINUTE, bar.close);
        let said = |call: &SinkCall| match call {
            SinkCall::CloseBar { bar, .. } => Some(format!("close {}", one(bar))),
            SinkCall::FillBars { bars, .. } => {
                Some(format!("fill {}", bars.iter().map(one).collect::<Vec<_>>().join(" ")))
            }
            SinkCall::FormingBar { bar, .. } => Some(format!("forming {}", one(bar))),
            _ => None,
        };
        sink.recorded().iter().filter_map(said).collect()
    };
    let wrote_last = |line: &str| written().last().is_some_and(|last| last == line);
    // The connection the candle stream is subscribed on now.
    let live = || {
        wait_until("the candle subscribe", || wire.conn_sent("candle").is_some());
        wire.conn_sent("candle").expect("subscribed")
    };

    let conn = live();
    conn.push(&candle(t0, "10"));
    conn.push(&candle(t0 + MINUTE, "20"));
    wait_until("minute 1 forming", || wrote_last("forming 1:20"));
    assert_eq!(written(), ["forming 0:10", "close 0:10", "forming 1:20"], "live, with no seed");

    clock.store(t0 + 2 * MINUTE + 30_000, Ordering::SeqCst);
    conn.reset();
    wait_until("the fill's ask", || asked.lock().unwrap().len() == 1);
    let ask: Value = serde_json::from_str(&asked.lock().unwrap()[0]).unwrap();
    assert_eq!(ask["type"], "candleSnapshot");
    assert_eq!(
        (ask["req"]["coin"].as_str(), ask["req"]["interval"].as_str()),
        (Some("BTC"), Some("1m")),
        "the coin and the interval the stream subscribes"
    );
    let ms = |key: &str| ask["req"][key].as_i64().expect("a time in ms");
    assert_eq!(ms("endTime") - ms("startTime"), FILL_WINDOW_BARS * MINUTE, "the newest window");

    let conn = live();
    conn.push(&candle(t0 + 2 * MINUTE, "40"));
    // A frame of a coin nobody holds is counted when it is read: the candle before it has reached the lane by then.
    conn.push(
        r#"{"channel":"bbo","data":{"coin":"ETH","time":1,"bbo":[{"px":"1","sz":"2","n":1},{"px":"2","sz":"3","n":1}]}}"#,
    );
    wait_until("the candle to reach the lane", || engine.unroutable() == 1);
    assert_eq!(
        *inferred.0.lock().unwrap(),
        [(t0, 10.0), (t0 + MINUTE, 20.0)],
        "the stream closed minute 1 truncated, at the 20 it saw before the drop"
    );
    assert_eq!(written().len(), 3, "the truncated close waits behind the fill: {:?}", written());
    drop(go);
    wait_until("minute 2 forming", || wrote_last("forming 2:40"));
    assert_eq!(
        written(),
        ["forming 0:10", "close 0:10", "forming 1:20", "fill 1:30", "forming 2:40"],
        "the stored minute 1, never the truncated one"
    );
    assert_eq!(asked.lock().unwrap().len(), 1, "one ask");
    feeds.shutdown();
}

/// **What one bars fill costs, and which gate it passes** (the rate row, read before the flip): one `candleSnapshot`,
/// 20 of the venue's 1,200 a minute per IP, which the seed worker charges into the ledger. The row meters no weighted
/// `history`, so the worker builds no gate of its own for this pool whatever the engine row's percent: the fill's
/// gate is the ONE transport's ([`HyperliquidBus`]'s `fills`). Nothing else of this venue seeds by REST.
#[test]
fn a_bars_fill_costs_one_candle_snapshot_of_the_per_ip_pool() {
    use vike_bridge_core::data_client::bus::seed::seed_budget_per_min;
    let bus = loaded(VenueNetwork::Mainnet);
    let cost = bus.seed_cost(&bars());
    assert_eq!((cost.pool, cost.weight), ("info", 20));
    assert_eq!(vike_venues::venue_rate_limits::HYPERLIQUID.rest_ip_weight.admitted(), 1200);
    assert_eq!(seed_budget_per_min("hyperliquid", cost.market, 100), None, "no worker gate");
    let book = DataClientBusStream::Book(Symbol::new("BTCUSDC.P"));
    assert_eq!(bus.seed_cost(&book).weight, 0, "a book seeds on its own stream");
}

/// HL's answer to a BTC `trades` subscribe, the frame before its unflagged history.
const TRADES_ACK: &str = r#"{"channel":"subscriptionResponse","data":{"method":"subscribe","subscription":{"type":"trades","coin":"BTC"}}}"#;

/// A `trades` frame of `(time, tid)` prints, each a 0.5 buy priced at its `tid`, so a print reads back by its price.
fn trades(prints: &[(i64, u64)]) -> String {
    let rows: Vec<String> = prints
        .iter()
        .map(|(time, tid)| {
            format!(
                r#"{{"coin":"BTC","side":"B","px":"{tid}","sz":"0.5","time":{time},"hash":"0x0","tid":{tid}}}"#
            )
        })
        .collect();
    format!(r#"{{"channel":"trades","data":[{}]}}"#, rows.join(","))
}

/// The prints `frames` land on one trades stream's decoder, as `(time, price)`.
fn landed(state: &mut DataClientBusDecoder, frames: &[String]) -> Vec<(i64, f64)> {
    let stream = DataClientBusStream::Trades(Symbol::new("BTCUSDC.P"));
    let mut out = Vec::new();
    for frame in frames {
        for event in decode(&stream, state, frame) {
            if let DataClientEvent::Trades(prints) = event {
                out.extend(prints.iter().map(|t| (t.timestamp, t.price)));
            }
        }
    }
    out
}

/// **A subscribe's history is not a print**: HL answers a `trades` subscribe with its ack and then the coin's last
/// prints, flagged by nothing, and only the prints after that frame land. A coin that never traded answers with an
/// EMPTY history frame, which is still the history: the first print after it lands.
#[test]
fn a_trades_subscribes_history_lands_nothing() {
    for history in [trades(&[(1_000, 7), (1_000, 3), (1_500, 9)]), trades(&[])] {
        let frames = [
            TRADES_ACK.to_string(),
            history,
            r#"{"channel":"pong"}"#.into(),
            trades(&[(2_000, 1)]),
        ];
        assert_eq!(landed(&mut None, &frames), [(2_000, 1.0)], "{frames:?}");
    }
}

/// **A reconnect lands no print twice and nothing from its history**: the trades stream's ONE cursor (the engine keeps
/// it across its connection's sessions as it replays the subscribe) over a session, then the session a drop reopened.
/// The second history repeats what the first session landed plus a print made while the socket was down (lost: a gap);
/// the next block shares the history's last millisecond, where a repeated `tid` is not a new print and an unseen one is.
#[test]
fn a_reconnect_replays_no_print() {
    let frames = [
        TRADES_ACK.to_string(),
        trades(&[(900, 5)]),
        trades(&[(1_000, 7), (1_000, 3)]),
        trades(&[(1_100, 2)]),
        TRADES_ACK.to_string(),
        trades(&[(1_000, 7), (1_000, 3), (1_100, 2), (1_200, 8)]),
        trades(&[(1_200, 8), (1_200, 4)]),
        trades(&[(1_300, 6)]),
    ];
    assert_eq!(
        landed(&mut None, &frames),
        [(1_000, 7.0), (1_000, 3.0), (1_100, 2.0), (1_200, 4.0), (1_300, 6.0)]
    );
}

/// The pairing PREDICATE (mark-slot semantics, W2-T4): every row but a SPOT pair pairs a mark stream (the client
/// adds the venue's `mark_streams` row); a spot pair's ctx channel carries no `markPx`. The class is the loaded
/// row's, never the name's: before the list is loaded a bars subscription pairs one, and the mark stream decides
/// (a spot pair's is refused in words).
#[test]
fn only_perps_pair_a_mark_stream() {
    assert!(should_pair_mark(Some(AssetClass::CryptoPerp)));
    assert!(!should_pair_mark(Some(AssetClass::CryptoSpot)), "spot carries no markPx");
    assert!(should_pair_mark(None), "not loaded yet: the mark stream waits and decides");
    let bus = loaded(VenueNetwork::Mainnet);
    assert!(bus.pairs_mark("BTCUSDC.P"), "the venue half asks the one predicate");
    assert!(!bus.pairs_mark("HYPEUSDC"), "the loaded row says spot");
    assert!(on(VenueNetwork::Mainnet).pairs_mark("HYPEUSDC"), "no list: the stream decides");
    let Err(why) = bus.wire(&DataClientBusStream::Mark(Symbol::new("HYPEUSDC"))) else {
        panic!("a spot pair has no venue mark")
    };
    let refusal = RefusalHyperliquidFeed::SpotHasNoMark { symbol: "HYPEUSDC".to_string() };
    assert_eq!(why, refusal.carried());
}

/// The default this feed runs and the one `config show` prints are ONE fact: the charter constant
/// is `venue.hyperliquid.mark_streams`'s declared default.
#[test]
fn the_charter_default_is_the_declared_fields() {
    market_feed_pins::charter_default_is_declared(
        "hyperliquid",
        <HyperliquidBus as DataClientBusClientVenue>::MARK_STREAMS_DEFAULT_ON,
    );
}

/// Every connection, whatever its class, dials the network's bare socket and pings with the app-level ping at the pump
/// row's cadence, sending no subscribe of its own (the engine's messages subscribe its streams); every stream is
/// live-only (no REST warm-up) and its book is a snapshot each frame, with no timer.
#[test]
fn every_connection_pings_on_the_networks_bare_socket() {
    let bus = loaded(VenueNetwork::Testnet);
    let knobs = vike_bridge_core::websocket_session::spec::row("hyperliquid");
    for class in MarketDataClass::ALL {
        let opts = bus.session(class, &bus.ws);
        assert_eq!(
            opts.keepalive.map(|k| (k.payload, k.every)),
            knobs.keepalive_every.map(|e| (PING_MESSAGE, e))
        );
        assert!(opts.subscribe.is_none(), "{class:?}: the engine subscribes");
    }
    let wire = bus.wire(&DataClientBusStream::Trades(Symbol::new("BTCUSDC.P"))).expect("routed");
    assert_eq!(wire.route, "wss://api.hyperliquid-testnet.xyz/ws");
    assert_eq!(bus.dial_url(&wire.route, &[wire.name.as_str()]), wire.route, "a bare dial");
    const { assert!(!<HyperliquidBus as DataClientBusVenue>::DIAL_CARRIES_STREAMS) };
    const { assert!(!<HyperliquidBus as DataClientBusClientVenue>::SEEDS_BARS) };
    assert!(bus.depth_timings().reseed_interval.is_none());
}

/// Four `l2Book` pushes as mainnet sent them (2026-12-14: BTC twice, ETH, HYPE; 20 levels a side).
const L2BOOK_MAINNET: &str = include_str!("../../tests/fixtures/l2book_mainnet.jsonl");

/// **Every `l2Book` push is a whole book**: it seeds the book (its venue `time` the sequence, its levels as the venue
/// sent them), and a frame of another shape is none.
#[test]
fn every_l2book_push_is_a_whole_book() {
    let bus = loaded(VenueNetwork::Mainnet);
    for txt in L2BOOK_MAINNET.lines() {
        let snap = crate::feed::decode::decode_l2book(txt).expect("the venue's own shape");
        let ((seq, bids, asks), ts) = bus.book_snapshot(txt).expect("a whole book");
        assert_eq!((seq, bids, asks, ts), (snap.time as u64, snap.bids, snap.asks, snap.time));
    }
    assert_eq!(bus.book_snapshot(r#"{"channel":"pong"}"#), None);
    assert_eq!(bus.book_snapshot(TRADES_ACK), None);
}

/// **The DOM through the engine**: a session client's `subscribe_depth` holds the coin's `l2Book`, and each recorded
/// push lands as an `l2_snapshot` of every level, on the grid its levels infer, under the user name.
#[test]
fn the_dom_lands_each_push_on_its_inferred_grid() {
    let (engine, wire) = engine(loaded(VenueNetwork::Mainnet), 1);
    let sink = Arc::new(RecordingSink::default());
    let mut feeds = DataClientBusClient::new(Arc::clone(&engine), sink.clone(), || {});
    feeds.subscribe_depth(Symbol::new("BTCUSDC.P")).expect("held");
    wait_until("the l2Book subscribe", || {
        wire.conns().first().is_some_and(|c| c.sent().iter().any(|s| s.contains("l2Book")))
    });
    let conn = wire.conns().remove(0);
    let pushes: Vec<&str> = L2BOOK_MAINNET.lines().take(2).collect(); // BTC twice
    for push in &pushes {
        conn.push(push);
    }
    wait_until("both pushes", || sink.l2_snapshots().len() == 2);
    for ((venue, symbol, tick, bids, asks, _), push) in sink.l2_snapshots().iter().zip(&pushes) {
        let snap = crate::feed::decode::decode_l2book(push).expect("a push");
        assert_eq!((venue.as_str(), symbol.as_str(), *tick), ("hyperliquid", "BTCUSDC.P", 1.0));
        assert_eq!((bids.len(), asks.len()), (snap.bids.len(), snap.asks.len()), "every level");
        assert_eq!((bids[0].price, asks[0].price), (snap.bids[0].price, snap.asks[0].price));
    }
    feeds.shutdown();
}

/// **Frames route by symbol**: two coins' top of book on ONE shared connection (`2` a connection), a perpetual and a
/// spot pair; each `bbo` lands on its own symbol's holder alone, and a coin nobody holds is dropped and counted.
#[test]
fn frames_route_by_symbol() {
    let (engine, wire) = engine(loaded(VenueNetwork::Mainnet), 2);
    let (perp, spot) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _a =
        hold(&engine, DataClientBusStream::Top(Symbol::new("BTCUSDC.P")), &perp).expect("held");
    let _b = hold(&engine, DataClientBusStream::Top(Symbol::new("HYPEUSDC")), &spot).expect("held");
    wait_until("both subscribed", || {
        wire.conns()
            .first()
            .is_some_and(|c| c.sent().iter().filter(|s| s.contains("\"bbo\"")).count() == 2)
    });
    assert_eq!(engine.connections().len(), 1, "one shared connection");
    let bbo = |coin: &str, bid: &str| {
        format!(
            r#"{{"channel":"bbo","data":{{"coin":"{coin}","time":1,"bbo":[{{"px":"{bid}","sz":"2","n":1}},{{"px":"99","sz":"3","n":1}}]}}}}"#
        )
    };
    let conn = wire.conns().remove(0);
    conn.push(&bbo("@107", "2"));
    conn.push(&bbo("BTC", "1"));
    conn.push(&bbo("ETH", "9"));
    wait_until("both quotes and the dropped one", || {
        !perp.0.lock().unwrap().is_empty()
            && !spot.0.lock().unwrap().is_empty()
            && engine.unroutable() == 1
    });
    assert_eq!(
        (perp.0.lock().unwrap().clone(), spot.0.lock().unwrap().clone()),
        (vec![1.0], vec![2.0])
    );
}

/// **The per-IP ceiling holds with the order sockets counted**: hyperliquid allows 10 connections per IP, its exec
/// side's user-data sockets included. With two accounts' user-data sockets counted ([`USER_DATA_SOCKET`]: a connection
/// and two subscriptions each), a connection-per-stream engine opens 8 streams and refuses the 9th in words, dialling
/// nothing; when an account's socket goes, the 9th opens. The network's budget is ONE per process, the engine's and the
/// exec side's alike.
#[test]
fn the_per_ip_ceiling_holds_with_the_order_sockets_counted() {
    let bus = loaded(VenueNetwork::Testnet);
    let budget = Arc::clone(&bus.budget);
    let (engine, wire) = engine(bus, 1);
    let mut accounts = vec![budget.count(USER_DATA_SOCKET), budget.count(USER_DATA_SOCKET)];
    let symbol = Symbol::new("BTCUSDC.P");
    let interval = |word: &str| BarInterval::from_word(word).expect("an interval");
    let mut streams = vec![
        DataClientBusStream::Top(symbol),
        DataClientBusStream::Trades(symbol),
        DataClientBusStream::Book(symbol),
        DataClientBusStream::Mark(symbol),
    ];
    streams.extend(
        ["1m", "5m", "15m", "1h", "4h"].map(|w| DataClientBusStream::Bars(symbol, interval(w))),
    );
    let heard = Arc::new(Heard::default());
    let mut leases: Vec<DataClientBusLease> = streams[..8]
        .iter()
        .map(|s| hold(&engine, *s, &heard).expect("under the ceiling"))
        .collect();
    assert_eq!(budget.used(), DataClientBusIpUse { connections: 10, subscriptions: 12 });
    let Err(DataClientError::Cap(refusal)) = hold(&engine, streams[8], &heard) else {
        panic!("the 11th connection of the IP")
    };
    let words = refusal.text();
    assert!(
        words.contains("10 market-data and order-side connections are open")
            && words.contains("`candle BTC 4h` was not subscribed"),
        "{words}"
    );
    wait_until("the eight dialled", || wire.conns().len() == 8);
    assert_eq!(engine.connections().len(), 8, "the refused stream dialled nothing");
    drop(accounts.pop());
    leases.push(hold(&engine, streams[8], &heard).expect("an account's socket went: room for one"));
    assert_eq!(budget.used().connections, 10);
    assert!(
        Arc::ptr_eq(&on(VenueNetwork::Testnet).budget, &ip_budget(VenueNetwork::Testnet)),
        "one per network"
    );
    assert!(!Arc::ptr_eq(&ip_budget(VenueNetwork::Mainnet), &ip_budget(VenueNetwork::Testnet)));
}

/// The book refusal is the declared caps row's (`book: false`), in the words every venue's refusal reads
/// (owner ruling B-21): an `l2Book` is a whole book every frame, with no delta lane to record.
#[test]
fn book_is_unsupported() {
    let (engine, _wire) = engine(loaded(VenueNetwork::Mainnet), 1);
    let mut feeds = DataClientBusClient::new(engine, Arc::new(RecordingSink::default()), || {});
    assert_matches!(
        feeds.subscribe_book(Symbol::new("BTCUSDC.P")),
        Err(DataClientError::Unsupported(
            "venue's declared VenueCapabilities.live_data serves no lossless L2 book lane"
        ))
    );
    feeds.shutdown();
}

/// A synthetic testnet symbology: the perp `BTCUSDC.P` (coin `BTC`) and the spot pair `HYPEUSDC` (coin `@107`).
fn test_symbology() -> Symbology {
    let meta = serde_json::json!({"universe": [{"name": "BTC", "szDecimals": 5}]});
    let spot = serde_json::json!({
        "tokens": [
            {"name": "USDC", "szDecimals": 8, "index": 0},
            {"name": "HYPE", "szDecimals": 2, "index": 150}
        ],
        "universe": [{"name": "@107", "tokens": [150, 0], "index": 107}]
    });
    Symbology::from_meta(&meta, &spot)
}

/// On the seed's mainnet rows: byte for byte the socket and REST host it dialled before.
#[test]
fn the_mainnet_venue_half_dials_the_mainnet_rows() {
    let bus = on(VenueNetwork::Mainnet);
    assert_eq!(bus.ws, "wss://api.hyperliquid.xyz/ws", "mainnet");
    assert_eq!(bus.rest, "https://api.hyperliquid.xyz");
}

/// **A user name resolves to its row's coin through the loaded symbology** (decision 0290): a perpetual
/// `BTCUSDC.P` is `BTC`, a spot pair `HYPEUSDC` is `@107`. A name the loaded list holds no row of (an old
/// spelling, the wire coin, an unknown pair) is REFUSED in words: never subscribed as its own coin.
#[test]
fn resolve_coin_resolves_a_user_name_via_symbology_and_refuses_a_name_it_lacks() {
    let bus = loaded(VenueNetwork::Testnet);
    let cell = bus.symbology_cell(); // already populated
    assert_eq!(resolve_coin(&cell, "HYPEUSDC").as_deref(), Ok("@107"), "spot pair → @-coin");
    assert_eq!(resolve_coin(&cell, "BTCUSDC.P").as_deref(), Ok("BTC"), "perpetual → its coin");
    for unknown in ["BTC", "HYPE/USDC", "@107", "FOOBAR"] {
        let why = resolve_coin(&cell, unknown).expect_err(unknown);
        assert_matches!(
            &why,
            RefusalHyperliquidFeed::NoInstrument { symbol, .. } if symbol == unknown,
            "{why}"
        );
    }
    assert_eq!(bus.ws, "wss://api.hyperliquid-testnet.xyz/ws", "the testnet's own row");
    assert_eq!(bus.rest, "https://api.hyperliquid-testnet.xyz");
}

/// **An unloaded symbology refuses rather than subscribing** (audit flag HL-3): with no list loaded within the
/// wait, the stream is refused in words and names no coin, never the raw user name.
#[test]
fn an_unloaded_symbology_refuses_rather_than_subscribing_the_raw_name() {
    let cell: Arc<Mutex<Option<Arc<Symbology>>>> = Arc::new(Mutex::new(None));
    let why = resolve_instrument(&cell, "BTCUSDC.P", Duration::from_millis(50))
        .expect_err("nothing is loaded");
    let symbol = "BTCUSDC.P".to_string();
    assert_eq!(why, RefusalHyperliquidFeed::ListNotLoaded { symbol, wait_ms: 50 });
}

/// A feed whose rows lack its network's `data` socket is refused, naming the row: nothing is dialled.
#[test]
fn a_feed_with_no_data_row_is_refused() {
    let none = vike_venues::venue_urls::VenueUrls::from_rows("hyperliquid", std::iter::empty());
    let Err(why) = HyperliquidBus::new(VenueNetwork::Mainnet, &none) else { panic!("no row") };
    assert!(why.to_string().contains("no address row for live data ws"), "{why}");
}

#[test]
fn resolve_coin_waits_for_late_symbology() {
    // The exact race the wait closes: a subscribe fires BEFORE the background symbology load finishes.
    // resolve_coin must block (briefly, well under SYMBOLOGY_WAIT) until the cell fills, then resolve the
    // @-coin — never return the raw symbol.
    let cell: Arc<Mutex<Option<Arc<Symbology>>>> = Arc::new(Mutex::new(None));
    let writer = Arc::clone(&cell);
    let h = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        *writer.lock().unwrap() = Some(Arc::new(test_symbology()));
    });
    assert_eq!(
        resolve_coin(&cell, "HYPEUSDC").as_deref(),
        Ok("@107"),
        "waited for the late load, then resolved"
    );
    h.join().unwrap();
}

/// A perpetual's `activeAssetCtx` lands its hourly funding under the user name and the venue's mark, both stamped at
/// receipt (the frame states no time).
#[test]
fn a_ctx_frame_lands_the_funding_and_the_mark() {
    let stream = DataClientBusStream::Mark(Symbol::new("BTCUSDC.P"));
    let frame = r#"{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"markPx":"27123.5","oraclePx":"27120.0","funding":"0.0001"}}}"#;
    let events = decode(&stream, &mut None, frame);
    let [DataClientEvent::Funding(funding), DataClientEvent::Mark(mark)] = &events[..] else {
        panic!("{events:?}")
    };
    assert_eq!(
        (funding.symbol.as_str(), funding.rate, funding.price),
        ("BTCUSDC.P", 0.0001, Some(27_120.0))
    );
    assert_eq!(mark.px.to_bits(), 27_123.5_f64.to_bits());
    assert!(mark.ts > 0 && mark.ts == funding.timestamp, "stamped at receipt");
}

// ---- activeAssetCtx mark stream (mark-slot semantics, W2-T4), scripted-frame style ----

/// A real-shaped `activeAssetCtx` frame → the venue's `markPx` bits (a decimal string; a bare
/// number is tolerated too — the pump stamps receive time as the mark's ts).
#[test]
fn mark_from_active_asset_ctx_frame() {
    let frame: Value = serde_json::from_str(
            r#"{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"markPx":"27123.5","oraclePx":"27120.0","funding":"0.0001"}}}"#,
        )
        .unwrap();
    assert_eq!(mark_from_frame(&frame).unwrap().to_bits(), 27_123.5_f64.to_bits());

    let numeric: Value = serde_json::from_str(
        r#"{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"markPx":42.0}}}"#,
    )
    .unwrap();
    assert_eq!(mark_from_frame(&numeric).unwrap().to_bits(), 42.0_f64.to_bits());
}

/// **The hourly funding rate of an `activeAssetCtx` frame RECORDED on 2026-11-08** (the public socket, no
/// key): `ctx.funding` is the rate in force, the settlement is the next whole hour after the observation,
/// and the price it is charged on is the ORACLE price, not the mark. Another channel, or a frame whose rate
/// is missing, states nothing; a broken oracle price leaves the price out (the mark then decides).
#[test]
fn funding_from_a_recorded_active_asset_ctx_frame() {
    let recorded: Value = serde_json::from_str(
        r#"{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"funding":"0.0000125","openInterest":"41717.9924","prevDayPx":"75740.0","dayNtlVlm":"457112613.834290266","premium":"-0.0003154781","oraclePx":"76075.0","markPx":"76050.0","midPx":"76050.5","impactPxs":["76050.0","76051.0"],"dayBaseVlm":"6028.04017"}}}"#,
    )
    .unwrap();
    let observed = 1_794_153_423_000; // 15:57:03 UTC
    let f = funding_from_frame(&recorded, "BTC", observed).expect("the frame states a rate");
    assert_eq!(
        f,
        vike_marketdata::FundingRate {
            timestamp: observed,
            symbol: "BTC".to_string(),
            rate: 0.0000125,
            interval_ms: Some(3_600_000),
            next_timestamp: Some(1_794_153_600_000), // 16:00 UTC
            predicted: None,
            price: Some(76_075.0),
        }
    );
    // An observation exactly ON the hour belongs to the NEXT settlement (the one at the hour is paid).
    let on_the_hour = funding_from_frame(&recorded, "BTC", 1_794_153_600_000).unwrap();
    assert_eq!(on_the_hour.next_timestamp, Some(1_794_157_200_000));
    let candle: Value = serde_json::from_str(r#"{"channel":"candle","data":{"t":1}}"#).unwrap();
    assert_eq!(funding_from_frame(&candle, "BTC", observed), None);
    let no_rate: Value = serde_json::from_str(
        r#"{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"markPx":"1.0"}}}"#,
    )
    .unwrap();
    assert_eq!(funding_from_frame(&no_rate, "BTC", observed), None);
    let bad_oracle: Value = serde_json::from_str(
        r#"{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"funding":"0.0001","oraclePx":"0"}}}"#,
    )
    .unwrap();
    assert_eq!(funding_from_frame(&bad_oracle, "BTC", observed).unwrap().price, None);
}

/// A non-`activeAssetCtx` channel, a missing ctx/markPx, and a dead (0/neg/NaN) mark all yield
/// `None` — never a bogus mark into the `PriceBoard` mark slot.
#[test]
fn mark_from_frame_rejects_wrong_channel_and_dead_marks() {
    let candle: Value =
        serde_json::from_str(r#"{"channel":"candle","data":{"t":1,"c":"5"}}"#).unwrap();
    assert!(mark_from_frame(&candle).is_none(), "wrong channel");

    let no_context: Value =
        serde_json::from_str(r#"{"channel":"activeAssetCtx","data":{"coin":"BTC"}}"#).unwrap();
    assert!(mark_from_frame(&no_context).is_none(), "missing ctx");

    for dead in ["0", "-1.0", "nan"] {
        let f: Value = serde_json::from_str(&format!(
            r#"{{"channel":"activeAssetCtx","data":{{"ctx":{{"markPx":"{dead}"}}}}}}"#
        ))
        .unwrap();
        assert!(mark_from_frame(&f).is_none(), "dead mark {dead} rejected");
    }
}

/// **The background symbology's ladder, pinned before it moved to the shared ladder (`vike_utility::retry`)**: three tries
/// of the two reads (`meta` then `spotMeta`, both asked on every try), 5 s apart and no pause after the last,
/// one `warn` on `vike_hyperliquid` per failed try (the last included) naming the try and the first read's
/// error, and then the thread ends with the cell still empty. Every read is answered 503, which `/info` itself
/// asks again (`HyperliquidTransport::info`), but the tries are this read's ONE retry layer: each read is asked
/// once per try (`info_once`), six requests in all, never eighteen. The lines are said on the symbology's own
/// thread, so the process-wide capture reads them.
#[cfg(feature = "execution")]
#[test]
fn the_background_symbology_tries_three_times_five_seconds_apart_then_gives_up() {
    use std::time::{Duration, Instant};
    const REFUSED: &str =
        "HTTP/1.1 503 Service Unavailable\r\ncontent-length: 3\r\nconnection: close\r\n\r\nbad";
    const WORDS: &str =
        "the feed's spot symbology could not be read; a spot pair is priced only once it is";
    let journal = || -> Vec<(tracing::Level, String, String)> {
        vike_log::capture::global("vike_hyperliquid")
            .into_iter()
            .filter(|line| line.message == WORDS)
            .map(|line| {
                let field = |name: &str| line.field(name).unwrap_or_default().to_string();
                (line.level, field("attempt"), field("why"))
            })
            .collect()
    };
    assert!(journal().is_empty(), "the capture is installed before the thread exists");
    let (once, _) = crate::test_support::info_server(|_| REFUSED);
    let refused = crate::transport::HyperliquidTransport::new(VenueNetwork::Testnet, &once)
        .info_once(&serde_json::json!({ "type": "meta" }))
        .expect_err("refused");
    let arrived = Arc::new(Mutex::new(Vec::new()));
    let at = Arc::clone(&arrived);
    let (rest, bodies) = crate::test_support::info_server(move |_| {
        at.lock().unwrap().push(Instant::now());
        REFUSED
    });
    let spec = HyperliquidBus {
        network: VenueNetwork::Testnet,
        ws: String::new(),
        rest,
        fills: OnceLock::new(),
        symbology: Arc::default(),
        budget: Arc::default(),
    };
    let cell = spec.symbology_cell();
    let started = Instant::now();
    let _spec = spec.with_background_symbology();
    // the thread holds a third handle on the cell (beside the spec's and this one) until it ends
    while Arc::strong_count(&cell) > 2 {
        assert!(started.elapsed() < Duration::from_secs(60), "the symbology thread never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(cell.lock().unwrap().is_none(), "nothing was read, so nothing is resolved");
    let kinds: Vec<String> = bodies
        .lock()
        .unwrap()
        .iter()
        .map(|body| {
            serde_json::from_str::<Value>(body).unwrap()["type"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(kinds, ["meta", "spotMeta", "meta", "spotMeta", "meta", "spotMeta"]);
    let at = arrived.lock().unwrap().clone();
    let five = Duration::from_secs(5);
    assert!(at[2] - at[1] >= five && at[4] - at[3] >= five, "5 s between tries: {at:?}");
    assert!(at[1] - at[0] < five && at[3] - at[2] < five && at[5] - at[4] < five, "{at:?}");
    let why = format!("{:?}", Some(refused.to_string()));
    let failed = |attempt: &str| (tracing::Level::WARN, attempt.to_string(), why.clone());
    assert_eq!(journal(), [failed("1"), failed("2"), failed("3")]);
}
