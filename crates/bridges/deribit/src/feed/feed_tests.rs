use super::{BarFolder, BarRoll, DEPTH_LEVELS, DeribitBus, KEEPALIVE_PING};
use std::assert_matches;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use vike_bridge_core::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusEngine, DataClientBusFrame, DataClientBusHolder, DataClientBusHolderEvent,
    DataClientBusLease, DataClientBusRefused, DataClientBusStream, DataClientBusVenue,
};
use vike_bridge_core::data_client::bus::seed::DataClientBusPriority;
use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::{WebsocketSessionDepthOperation, infer_tick_size};
use vike_bridge_core::klines::kline_to_bar;
use vike_data::RecordingSink;
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{L2Book, L2BookLevel, Symbol};
use vike_model::{DataLane, StreamLabel, StreamStatus, Venue};

/// deribit's venue half on the release's seed rows, with the committed listing held as the kept list (a stream is
/// asked for by USER name, decision 0290).
fn bus() -> DeribitBus {
    crate::names::hold_deribit_kept_rows();
    DeribitBus::new(&vike_venues::venue_urls::VenueUrls::seed("deribit"))
        .expect("the seed holds deribit's live rows")
}

/// An engine over deribit's venue half at `n`, on a fake wire and the test's clock.
fn engine(
    n: usize,
    clock: &Arc<AtomicI64>,
) -> (Arc<DataClientBusEngine<DeribitBus>>, Arc<FakeWire>) {
    let wire = FakeWire::new();
    let clock = Arc::clone(clock);
    let engine = DataClientBusEngine::with_dial(
        bus(),
        super::engine_row_for_tests(n),
        wire.dial(),
        Arc::new(move || clock.load(Ordering::Relaxed)),
    )
    .expect("the engine serves deribit's row");
    (Arc::new(engine), wire)
}

/// What one holder heard, in order: a quote's bid, a book's sequence, its health.
#[derive(Default)]
struct Heard(Mutex<Vec<String>>);

impl Heard {
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl DataClientBusHolder for Heard {
    fn event(&self, _stream: &DataClientBusStream, event: DataClientBusHolderEvent<'_>) {
        let line = match event {
            DataClientBusHolderEvent::Data(DataClientEvent::Quote(q), _) => {
                format!("quote {}", q.bid)
            }
            DataClientBusHolderEvent::Data(other, _) => format!("data {other:?}"),
            DataClientBusHolderEvent::Book(book) => format!("book {}", book.last_sequence),
            DataClientBusHolderEvent::Health(StreamStatus::GapStart { .. }) => "gap".to_string(),
            DataClientBusHolderEvent::Health(StreamStatus::Live { .. }) => "live".to_string(),
            DataClientBusHolderEvent::Health(_)
            | DataClientBusHolderEvent::Open
            | DataClientBusHolderEvent::Live
            | DataClientBusHolderEvent::Down(_) => return,
        };
        self.0.lock().unwrap().push(line);
    }
}

fn hold(
    engine: &DataClientBusEngine<DeribitBus>,
    stream: DataClientBusStream,
    holder: &Arc<Heard>,
) -> DataClientBusLease {
    engine
        .hold(
            stream,
            Arc::clone(holder) as Arc<dyn DataClientBusHolder>,
            None,
            DataClientBusPriority::Other,
        )
        .expect("held")
}

/// **The bar lane refuses an interval its resolution table has no code for, before any stream opens** (owner
/// ruling B-22: the gatewayhub's `BarIntervalGate` moved here, as the venue's `refuse_bars`), in the
/// tradehub's old `deribit_plan` words. The refusal is the table, in both directions.
#[test]
fn an_interval_without_a_resolution_code_is_refused_before_a_stream_opens() {
    use vike_data::{DataClient, DataClientError};
    let (engine, wire) = engine(1, &Arc::default());
    let mut feeds =
        DataClientBusClient::new(Arc::clone(&engine), Arc::new(RecordingSink::default()), || {});
    let four_hours = BarInterval::from_word("4h").expect("a bar interval");
    let Err(DataClientError::Subscribe(text)) =
        feeds.subscribe_bars(Symbol::new("BTCUSD.P"), four_hours)
    else {
        panic!("4h must be refused")
    };
    let refusal = crate::refusals::RefusalDeribitFeed::BarsIntervalUnserved {
        interval: "4h".to_string(),
        why: crate::refusals::RefusalDeribitHistory::UnsupportedInterval {
            interval: "4h".to_string(),
        },
    };
    assert_eq!(text.text(), refusal.to_string(), "the tradehub's wording");
    assert!(engine.connections().is_empty() && wire.conns().is_empty(), "nothing opened");
    for interval in ["1m", "3m", "5m", "10m", "15m", "30m", "1h", "2h"] {
        assert_eq!(
            super::refuse_bars_interval(interval).is_ok(),
            crate::history::resolution_code(interval).is_ok(),
            "{interval}"
        );
    }
    for interval in ["3h", "4h", "6h", "12h", "1d", "1w", "1M", "7m", ""] {
        assert!(super::refuse_bars_interval(interval).is_err(), "{interval:?} has no code");
    }
}

/// **A deribit `1d` is refused on BOTH lanes, history and live, while `1h` and `2h` are served** (owner,
/// 2026-12-16): the venue cuts its 3h-and-longer bars from 08:00 UTC, its settlement hour, so they are refused
/// like its 4h, and the refusal names the way out (build the frame from 1h).
#[test]
fn a_daily_bar_is_refused_on_history_and_live_while_one_and_two_hours_are_served() {
    use vike_data::source::{KlineSource, SourceError};
    use vike_data::{DataClient, DataClientError};
    let history = crate::history::KlineSourceDeribit::from_urls(
        &vike_venues::venue_urls::VenueUrls::seed("deribit"),
    )
    .expect("seeded");
    let Err(SourceError::Refused(why)) = history.fetch("BTC-PERPETUAL", "1d", 0, 1) else {
        panic!("a history 1d must be refused before the venue is asked")
    };
    let (engine, _wire) = engine(1, &Arc::default());
    let mut live =
        DataClientBusClient::new(Arc::clone(&engine), Arc::new(RecordingSink::default()), || {});
    let day = BarInterval::from_word("1d").expect("a bar interval");
    let Err(DataClientError::Subscribe(text)) = live.subscribe_bars(Symbol::new("BTCUSD.P"), day)
    else {
        panic!("a live 1d must be refused")
    };
    assert!(engine.connections().is_empty(), "nothing opened");
    for words in [why.text().to_string(), text.text().to_string()] {
        assert!(words.contains("08:00 UTC") && words.contains("run.timeframes"), "{words}");
    }
    for (interval, code) in [("1h", "60"), ("2h", "120")] {
        assert_eq!(crate::history::resolution_code(interval), Ok(code), "{interval}");
        assert!(super::refuse_bars_interval(interval).is_ok(), "{interval} streams");
    }
}

/// A perpetual's bars pair its `ticker.*.agg2`, read for its FUNDING alone (deribit's marks stream chain-wide through
/// the options feed): the ticker lands the hour's funding under the user name and no mark; a dated future, an option
/// and spot pair nothing, and a spot pair's paired stream is refused in words.
#[test]
fn a_perpetuals_bars_pair_its_ticker_for_the_funding_alone() {
    let bus = bus();
    assert!(bus.pairs_mark("BTCUSD.P") && !bus.pairs_mark("BTCUSDC"));
    let wire = bus
        .wire(&DataClientBusStream::Mark(Symbol::new("BTCUSD.P")))
        .expect("a perpetual's ticker");
    assert_eq!(wire.name, "ticker.BTC-PERPETUAL.agg2");
    assert!(bus.wire(&DataClientBusStream::Mark(Symbol::new("BTCUSDC"))).is_err());
    let ticker = r#"{"jsonrpc":"2.0","method":"subscription","params":{"channel":"ticker.BTC-PERPETUAL.agg2","data":{"timestamp":1794153424816,"instrument_name":"BTC-PERPETUAL","mark_price":75980.96,"index_price":75973.68,"current_funding":0.0001,"funding_8h":3.3e-6}}}"#;
    let mut events = Vec::new();
    let mut state = None;
    let stream = DataClientBusStream::Mark(Symbol::new("BTCUSD.P"));
    bus.decode(&stream, &mut state, ticker, &mut |event, _| events.push(event));
    let [DataClientEvent::Funding(funding)] = &events[..] else {
        panic!("the funding alone: {events:?}")
    };
    assert_eq!(funding.symbol, "BTCUSD.P", "under the user name");
}

/// A bars stream infers its closes with its OWN folder (the stream's decoder state): a roll lands the inferred close
/// ALONE, then the new bucket forming; a stale push lands nothing.
#[test]
fn a_bars_stream_infers_its_close_with_its_own_folder() {
    let bus = bus();
    let chart = |tick: i64, close: f64| {
        format!(
            r#"{{"jsonrpc":"2.0","method":"subscription","params":{{"channel":"chart.trades.BTC-PERPETUAL.1","data":{{"volume":0.5,"tick":{tick},"open":1.5,"low":1.0,"high":9.0,"cost":4.0,"close":{close}}}}}}}"#
        )
    };
    let stream = DataClientBusStream::Bars(
        Symbol::new("BTCUSD.P"),
        BarInterval::from_word("1m").expect("1m"),
    );
    let mut state = None;
    let mut decode = |frame: String| {
        let mut events = Vec::new();
        bus.decode(&stream, &mut state, &frame, &mut |event, _| events.push(event));
        events
    };
    assert_matches!(&decode(chart(120_000, 3.5))[..], [DataClientEvent::Bar(_)]);
    let rolled = decode(chart(180_000, 4.0));
    let [DataClientEvent::InferredClose(closed), DataClientEvent::Bar(forming)] = &rolled[..]
    else {
        panic!("{rolled:?}")
    };
    assert_eq!((closed.timestamp, closed.close), (120_000, 3.5));
    assert_eq!((forming.bar.timestamp, forming.closed), (180_000, false));
    assert!(decode(chart(120_000, 9.0)).is_empty(), "a stale push lands nothing");
}

/// The depth lane is DECLARED, so the gate every consumer reads — `vike_data::require_live_verb`,
/// which the datahub's `StreamLabel::Depth` and the desktop's `MarketDataSession::want` both call — admits it.
#[test]
fn depth_is_served_through_the_declared_row() {
    assert!(
        vike_data::require_live_verb(Venue::Deribit, DataLane::Tick(StreamLabel::Depth)).is_ok()
    );
    assert!(vike_venues::capabilities_for(Venue::Deribit).live_data.depth);
    assert_eq!(<DeribitBus as DataClientBusClientVenue>::DEPTH_LEVELS, DEPTH_LEVELS);
    assert_eq!(DEPTH_LEVELS, 200);
}

/// The keepalive payload is a well-formed `public/test` JSON-RPC request — the frame whose
/// reply resets the idle watchdog on a quiet channel (the row declares the cadence).
#[test]
fn keepalive_is_a_public_test_rpc() {
    let v: serde_json::Value = serde_json::from_str(KEEPALIVE_PING).unwrap();
    assert_eq!(v["method"], "public/test");
}

/// Every connection, whatever its class, sends this venue's `public/test` keepalive at the pump row's cadence and no
/// subscribe of its own (the engine's messages subscribe its streams), dials the bare mainnet socket, and runs the
/// book's depth row, with no timed re-seed (the owner's «да» to the plan's question 4).
#[test]
fn every_connection_pings_and_dials_the_bare_mainnet_socket() {
    let bus = bus();
    let knobs = vike_bridge_core::websocket_session::spec::row("deribit");
    for class in MarketDataClass::ALL {
        let opts = bus.session(class, "wss://www.deribit.com/ws/api/v2");
        assert_eq!(
            opts.keepalive.map(|k| (k.payload, k.every)),
            knobs.keepalive_every.map(|e| (KEEPALIVE_PING, e))
        );
        assert!(opts.subscribe.is_none(), "{class:?}: the engine subscribes");
        assert_eq!(opts.idle_threshold, Some(Duration::from_secs(60)));
    }
    const { assert!(!<DeribitBus as DataClientBusVenue>::DIAL_CARRIES_STREAMS) };
    assert_eq!(
        bus.dial_url("wss://www.deribit.com/ws/api/v2", &["quote.BTC-PERPETUAL"]),
        "wss://www.deribit.com/ws/api/v2"
    );
    let depth = bus.depth_timings();
    assert!(depth.reseed_interval.is_none(), "the chain catches every gap");
    assert_eq!(
        (depth.freshness_threshold(), depth.backoff()),
        (Duration::from_secs(120), Duration::from_secs(3))
    );
}

/// On the release's seed every stream dials the very socket and seed host the lanes dialled before; with no row the
/// venue half is refused, naming it. A venue name typed as a user name is no row.
#[test]
fn the_feed_dials_the_seeds_mainnet_rows_and_refuses_without_them() {
    let bus = bus();
    assert_eq!(bus.net.ws, "wss://www.deribit.com/ws/api/v2");
    assert_eq!(bus.net.rest, "https://www.deribit.com");
    let none = vike_venues::venue_urls::VenueUrls::from_rows("deribit", std::iter::empty());
    let why = DeribitBus::new(&none).expect_err("refused");
    assert!(why.to_string().contains("live data ws"), "{why}");
    let wire = bus.wire(&DataClientBusStream::Top(Symbol::new("BTCUSD.P"))).expect("routed");
    assert_eq!(
        (wire.route.as_str(), wire.name.as_str()),
        ("wss://www.deribit.com/ws/api/v2", "quote.BTC-PERPETUAL")
    );
    let why =
        bus.wire(&DataClientBusStream::Trades(Symbol::new("BTC-PERPETUAL"))).expect_err("refused");
    let no_row = crate::names::venue_name_of("BTC-PERPETUAL").expect_err("no kept row");
    assert_eq!(why, no_row.carried());
}

// ── BarFolder: the closed-bar inference ─────────────────────────────────────────────────────

fn bar(ts: i64, close: f64) -> vike_marketdata::Bar {
    kline_to_bar(ts, close, close, close, close, 1.0)
}

#[test]
fn the_first_push_forms_and_closes_nothing() {
    let mut f = BarFolder::new();
    let out = f.fold(bar(60_000, 100.0));
    assert_eq!(out, Some(BarRoll { closed: None, forming: bar(60_000, 100.0) }));
}

#[test]
fn a_same_bucket_push_updates_the_forming_picture() {
    let mut f = BarFolder::new();
    f.fold(bar(60_000, 100.0));
    let out = f.fold(bar(60_000, 101.0));
    assert_eq!(out, Some(BarRoll { closed: None, forming: bar(60_000, 101.0) }));
}

#[test]
fn a_newer_bucket_closes_the_held_one_at_its_last_state() {
    let mut f = BarFolder::new();
    f.fold(bar(60_000, 100.0));
    f.fold(bar(60_000, 101.0));
    let out = f.fold(bar(120_000, 102.0));
    assert_eq!(
        out,
        Some(BarRoll { closed: Some(bar(60_000, 101.0)), forming: bar(120_000, 102.0) }),
        "the close is the bucket's LAST observed state, not its first"
    );
}

/// A quiet instrument can skip buckets entirely (chart pushes are trade-driven): the held
/// bucket still closes; the skipped empties are NOT fabricated (module-doc honesty rule).
#[test]
fn a_bucket_jump_closes_the_held_bar_without_fabricating_empties() {
    let mut f = BarFolder::new();
    f.fold(bar(60_000, 100.0));
    let out = f.fold(bar(300_000, 105.0));
    assert_eq!(
        out,
        Some(BarRoll { closed: Some(bar(60_000, 100.0)), forming: bar(300_000, 105.0) })
    );
}

#[test]
fn an_older_bucket_is_stale_and_changes_nothing() {
    let mut f = BarFolder::new();
    f.fold(bar(120_000, 102.0));
    assert_eq!(f.fold(bar(60_000, 999.0)), None);
    // …and the forming picture is untouched.
    let out = f.fold(bar(120_000, 103.0));
    assert_eq!(out, Some(BarRoll { closed: None, forming: bar(120_000, 103.0) }));
}

// ── the book: its own snapshot, then the change chain ─────────────────────────────────────────

// REAL captures — 2026-10-04, keyless public mainnet (`wss://www.deribit.com/ws/api/v2`), one
// `public/subscribe` per instrument, nothing authenticated. Every key order, number spelling
// (`2.0e3`, `6.563e-5`) and the `prev_change_id`-LAST layout is as the venue sent it; only each
// side's level list was cut to its first four entries so the files stay readable. Line 0 is the
// subscribe ack, line 1 the snapshot, the rest the changes in wire order.
const BTC_PERPETUAL: &str = include_str!("../../tests/fixtures/book_depth/btc_perpetual.jsonl");
const BTC_USDC_PERPETUAL: &str =
    include_str!("../../tests/fixtures/book_depth/btc_usdc_perpetual.jsonl");
const BTC_USDC_SPOT: &str = include_str!("../../tests/fixtures/book_depth/btc_usdc_spot.jsonl");
/// The venue's real answer to `book.NOT-AN-INSTRUMENT.100ms`: an empty `result`, then silence.
const MATCHED_NO_CHANNEL: &str =
    include_str!("../../tests/fixtures/book_depth/subscribe_matched_no_channel.jsonl");

/// The three instrument SHAPES the datahub will be asked to subscribe: an inverse perpetual
/// (USD-notional contracts), a linear USDC perpetual and a spot pair (both base-coin amounts).
const INSTRUMENTS: [(&str, &str); 3] = [
    ("BTC-PERPETUAL", BTC_PERPETUAL),
    ("BTC_USDC-PERPETUAL", BTC_USDC_PERPETUAL),
    ("BTC_USDC", BTC_USDC_SPOT),
];

fn lines(fixture: &'static str) -> Vec<&'static str> {
    fixture.lines().collect()
}

/// The engine's book path over one frame: a `snapshot` seeds the book on the grid its own levels infer (`Updated(0)`
/// here); any other frame folds into the book it has, or anchors nothing.
fn step(
    bus: &DeribitBus,
    book: &mut Option<L2Book>,
    frame: &str,
) -> WebsocketSessionDepthOperation {
    if let Some(((seq, bids, asks), _)) = bus.book_snapshot(frame) {
        let mut fresh = L2Book::new(infer_tick_size(&bids, &asks));
        fresh.apply_snapshot(seq, &bids, &asks);
        *book = Some(fresh);
        return WebsocketSessionDepthOperation::Updated(0);
    }
    match book.as_mut() {
        Some(b) => bus.fold(frame, &mut [b]),
        None => WebsocketSessionDepthOperation::Ignored,
    }
}

/// Fold every line of `fixture` through the book path, returning the book and each verdict.
fn fold_all(fixture: &'static str) -> (Option<L2Book>, Vec<WebsocketSessionDepthOperation>) {
    let bus = bus();
    let mut book = None;
    let ops = lines(fixture).into_iter().map(|l| step(&bus, &mut book, l)).collect();
    (book, ops)
}

/// Instrument-name routing, against what the venue ACTUALLY named. For each of the three shapes the
/// channel this crate builds is the one the venue's own ack and its notifications carry, the reader routes a
/// notification by it, and the notification's `instrument_name` is the symbol subscribed — so the underscore in a
/// USDC name (`BTC_USDC-PERPETUAL`, `BTC_USDC`) is carried verbatim and nothing in the path rewrites it.
#[test]
fn every_instrument_shape_is_asked_for_by_the_channel_the_venue_named() {
    let bus = bus();
    for (instrument, fixture) in INSTRUMENTS {
        let ls = lines(fixture);
        let want = crate::feed::decode::book_channel(instrument);
        let user = crate::names::user_name_of(instrument);
        assert_eq!(
            bus.wire(&DataClientBusStream::Book(Symbol::new(&user))).expect("routed").name,
            want
        );
        let ack: serde_json::Value = serde_json::from_str(ls[0]).unwrap();
        assert_eq!(ack["result"][0], want, "{instrument}: the ack names the channel we ask for");
        let sub: serde_json::Value =
            serde_json::from_str(&bus.subscribe_frame(&[want.as_str()], 1)).unwrap();
        assert_eq!(sub["params"]["channels"][0], want, "{instrument}: and we ask for it verbatim");
        assert_eq!(
            bus.frame_stream(ls[0]),
            DataClientBusFrame::RefusedOf {
                of: DataClientBusRefused::RequestExcept(1, vec![want.clone()]),
                retry: false,
                why:
                    "Deribit subscribe matched no channel for it (an unknown or expired instrument)"
                        .to_string(),
            },
            "{instrument}: the ack answers its subscribe by id and serves the channel, so it refuses nothing"
        );
        assert_eq!(
            bus.frame_stream(ls[1]),
            DataClientBusFrame::Stream(want.as_str().into()),
            "{instrument}"
        );
        let snap: serde_json::Value = serde_json::from_str(ls[1]).unwrap();
        assert_eq!(snap["params"]["data"]["instrument_name"], instrument);
    }
}

/// An inverse perpetual: the captured chain (snapshot + four changes, with `new`/`change`/`delete`
/// all present) replays to the venue's book.
#[test]
fn an_inverse_perpetual_replays_its_captured_chain() {
    let (book, ops) = fold_all(BTC_PERPETUAL);
    assert_eq!(
        ops[0],
        WebsocketSessionDepthOperation::Ignored,
        "the subscribe ack is not a book frame"
    );
    assert_eq!(ops[1], WebsocketSessionDepthOperation::Updated(0), "the snapshot seeds the book");
    assert_eq!(
        ops[5],
        WebsocketSessionDepthOperation::Updated(1_791_120_410_684),
        "a change at its venue time"
    );
    assert!(
        ops[2..].iter().all(|op| matches!(op, WebsocketSessionDepthOperation::Updated(_))),
        "{ops:?}"
    );
    let book = book.expect("the snapshot anchored the book");
    assert_eq!(book.tick_size, 0.5, "the grid inferred from the snapshot's own levels");
    assert_eq!(book.last_sequence, 177_146_680_351, "anchored on the LAST change's id");
    assert_eq!(book.best_bid(), Some(L2BookLevel::new(85_217.5, 2_000.0)), "`2.0e3` parses");
    assert_eq!(book.best_ask(), Some(L2BookLevel::new(85_218.0, 174_870.0)));
    assert_eq!(book.bid_quantity_at(85_209.0), 10_780.0, "a `change` replaced the snapshot's 1940");
    assert_eq!(book.bid_quantity_at(84_301.5), 380.0, "a `new` bid joined");
    assert_eq!(book.ask_quantity_at(85_236.0), 300_000.0, "`3.0e5` parses");
    // 85239.0 was ADDED by the second change and DELETED by the third: gone, not a zero level.
    assert_eq!(book.ask_quantity_at(85_239.0), 0.0);
    // 85240.0 was added by the first change and re-`new`ed by the fourth: the later value stands.
    assert_eq!(book.ask_quantity_at(85_240.0), 7_790.0);
    assert_eq!(book.ask_quantity_at(85_240.5), 19_600.0, "`1.96e4` parses");
}

/// A linear USDC perpetual: fractional base-coin amounts, a 0.1 grid, and `bids: []` on a change
/// (a side the venue did not touch) — which is still a chained frame and still folds.
#[test]
fn a_linear_usdc_perpetual_folds_on_its_own_grid_and_an_untouched_side_is_not_a_fault() {
    let (book, ops) = fold_all(BTC_USDC_PERPETUAL);
    assert_eq!(ops[0], WebsocketSessionDepthOperation::Ignored);
    assert!(
        ops[1..].iter().all(|op| matches!(op, WebsocketSessionDepthOperation::Updated(_))),
        "{ops:?}"
    );
    let book = book.expect("anchored");
    // The book quantizes on an INFERRED tick, the smallest gap the snapshot shows, read as its decimal
    // (`vike_bridge_core::depth::infer_tick_size`), so a level reads back exact.
    assert_eq!(book.tick_size, 0.1, "the inferred tick is the decimal grid");
    assert_eq!(book.last_sequence, 200_328_940_309);
    let best = book.best_bid().expect("a best bid");
    assert_eq!(best.price, 85_217.4, "{best:?}");
    assert_eq!(best.qty, 1.2191);
    assert_eq!(book.ask_quantity_at(85_217.5), 1.719, "a `change` on the best ask");
    // 127826.3 was ADDED by the second change and DELETED by the third.
    assert_eq!(book.ask_quantity_at(127_826.3), 0.0);
}

/// A spot pair: a 0.01 grid, amounts down to a satoshi (`6.563e-5`), and `delete`s that land on
/// levels the snapshot actually held.
#[test]
fn a_spot_pair_folds_on_its_own_grid_and_deletes_remove_what_the_snapshot_held() {
    let (book, ops) = fold_all(BTC_USDC_SPOT);
    assert_eq!(ops[0], WebsocketSessionDepthOperation::Ignored);
    assert!(
        ops[1..].iter().all(|op| matches!(op, WebsocketSessionDepthOperation::Updated(_))),
        "{ops:?}"
    );
    let book = book.expect("anchored");
    assert_eq!(book.tick_size, 0.01, "the inferred tick is the decimal grid");
    assert_eq!(book.bid_quantity_at(85_197.0), 6.563e-5, "the exponent spelling parses exactly");
    assert_eq!(
        book.bid_quantity_at(85_195.5),
        0.0,
        "the first change deleted a level the snapshot held"
    );
    assert_eq!(
        book.bid_quantity_at(85_193.75),
        0.0,
        "added by the second change, deleted by the third"
    );
    assert_eq!(book.bid_quantity_at(85_197.01), 0.16209971);
    assert_eq!(book.ask_quantity_at(85_197.02), 0.04876869, "the LAST change's value stands");
}

/// A frame dropped between two changes is a [`WebsocketSessionDepthOperation::Gap`] — never a fold — and the book
/// it leaves behind is exactly the last good one.
#[test]
fn a_dropped_frame_is_a_gap_and_the_book_is_untouched() {
    let (bus, ls) = (bus(), lines(BTC_PERPETUAL));
    let mut book = None;
    step(&bus, &mut book, ls[1]);
    // ls[2] (the first change) never arrives; ls[3] chains to it, not to the snapshot.
    assert_eq!(step(&bus, &mut book, ls[3]), WebsocketSessionDepthOperation::Gap);
    let book = book.unwrap();
    assert_eq!(book.last_sequence, 177_146_678_834, "the anchor did not move across the gap");
    assert_eq!(
        book.bid_quantity_at(85_202.0),
        0.0,
        "…and nothing from the unchained frame was folded"
    );
}

/// A frame the book already reflects is ignored — NOT a gap, even though its `prev_change_id` no
/// longer matches the advanced anchor (the check-order rule in `crate::feed::decode`'s module doc).
#[test]
fn a_replayed_frame_is_ignored_not_a_gap() {
    let (bus, ls) = (bus(), lines(BTC_PERPETUAL));
    let mut book = None;
    step(&bus, &mut book, ls[1]);
    assert_matches!(step(&bus, &mut book, ls[2]), WebsocketSessionDepthOperation::Updated(_));
    assert_eq!(step(&bus, &mut book, ls[2]), WebsocketSessionDepthOperation::Ignored);
    assert_eq!(book.unwrap().last_sequence, 177_146_679_077);
}

/// A change that outruns its anchor — the session's first frame is not a snapshot — builds nothing.
#[test]
fn a_change_before_its_snapshot_anchors_nothing() {
    let (bus, ls) = (bus(), lines(BTC_PERPETUAL));
    let mut book = None;
    assert_eq!(step(&bus, &mut book, ls[2]), WebsocketSessionDepthOperation::Ignored);
    assert!(book.is_none(), "an unanchored change must not conjure a book");
}

/// A second snapshot (a re-subscribe's answer) re-anchors: the book is REPLACED, not merged.
#[test]
fn a_second_snapshot_replaces_the_book() {
    let (bus, ls) = (bus(), lines(BTC_PERPETUAL));
    let mut book = None;
    step(&bus, &mut book, ls[1]);
    step(&bus, &mut book, ls[2]);
    assert_eq!(book.as_ref().unwrap().ask_quantity_at(85_240.0), 13_000.0, "the change added it");
    step(&bus, &mut book, ls[1]);
    let book = book.unwrap();
    assert_eq!(book.last_sequence, 177_146_678_834);
    assert_eq!(book.ask_quantity_at(85_240.0), 0.0, "re-anchored: the earlier change is gone");
}

/// An EMPTY side is a real book, not a fault: a one-sided snapshot anchors and publishes the side it
/// has, and a snapshot of NOTHING anchors on the fallback grid. (SYNTHETIC — the captured books were
/// all two-sided; these are the captured shape with a side emptied.)
#[test]
fn an_empty_side_is_a_book_not_a_fault() {
    const ONE_SIDED: &str = r#"{"jsonrpc":"2.0","method":"subscription","params":{"channel":"book.BTC-PERPETUAL.100ms","data":{"timestamp":1791120409417,"type":"snapshot","change_id":10,"instrument_name":"BTC-PERPETUAL","bids":[["new",85217.5,2.0e3],["new",85217.0,10.0]],"asks":[]}}}"#;
    const EMPTY: &str = r#"{"jsonrpc":"2.0","method":"subscription","params":{"channel":"book.BTC-PERPETUAL.100ms","data":{"timestamp":1791120409417,"type":"snapshot","change_id":11,"instrument_name":"BTC-PERPETUAL","bids":[],"asks":[]}}}"#;
    let bus = bus();
    let mut book = None;
    step(&bus, &mut book, ONE_SIDED);
    let b = book.as_ref().unwrap();
    assert_eq!(b.best_ask(), None);
    assert_eq!((b.bid_levels(), b.ask_levels()), (2, 0));
    let (bids, asks) = b.top_n(DEPTH_LEVELS);
    assert_eq!((bids.len(), asks.len()), (2, 0));
    let mut empty = None;
    step(&bus, &mut empty, EMPTY);
    let e = empty.unwrap();
    assert_eq!((e.bid_levels(), e.ask_levels()), (0, 0));
    assert_eq!(e.tick_size, 0.01, "no level to infer a grid from: the shared fallback");
}

/// A refused subscribe is read as the engine's refusal of the request it answers, by its echoed `id` (decision 0336:
/// it ends nothing): the captured empty-`result` reply refuses every channel the request asked, for good, and so does
/// a partial one (measured 2026-12-20: `result` lists only the channels matched); a JSON-RPC `error` envelope refuses
/// the whole request, to be asked again when its code is a rate limit (SYNTHETIC envelopes: none was provoked). A
/// real ack serves its channel, a snapshot is its stream's, and the keepalive's reply is the connection's.
#[test]
fn only_a_refusal_is_read_as_one() {
    let bus = bus();
    assert_matches!(
        bus.frame_stream(MATCHED_NO_CHANNEL.trim()),
        DataClientBusFrame::RefusedOf { of: DataClientBusRefused::RequestExcept(1, served), retry: false, .. }
            if served.is_empty()
    );
    let partial = r#"{"jsonrpc":"2.0","id":42,"result":["quote.BTC-PERPETUAL"],"usIn":1797764710756029,"usOut":1797764710756094,"usDiff":65,"testnet":false}"#;
    assert_matches!(
        bus.frame_stream(partial),
        DataClientBusFrame::RefusedOf { of: DataClientBusRefused::RequestExcept(42, served), .. }
            if served == ["quote.BTC-PERPETUAL".to_string()]
    );
    let envelope = r#"{"jsonrpc":"2.0","id":7,"error":{"code":10009,"message":"invalid_params"}}"#;
    let DataClientBusFrame::RefusedOf { of: DataClientBusRefused::Request(7), retry: false, why } =
        bus.frame_stream(envelope)
    else {
        panic!("an error envelope refuses its request for good")
    };
    assert!(why.contains("10009") && why.contains("invalid_params"), "{why}");
    let limited =
        r#"{"jsonrpc":"2.0","id":8,"error":{"code":10028,"message":"too_many_requests"}}"#;
    assert_matches!(
        bus.frame_stream(limited),
        DataClientBusFrame::RefusedOf { of: DataClientBusRefused::Request(8), retry: true, .. },
        "a rate limit is asked again"
    );
    for (name, fixture) in INSTRUMENTS {
        let ls = lines(fixture);
        assert_matches!(
            bus.frame_stream(ls[0]),
            DataClientBusFrame::RefusedOf { of: DataClientBusRefused::RequestExcept(1, served), .. }
                if served.len() == 1,
            "{name}: a real ack serves its channel"
        );
        assert_matches!(
            bus.frame_stream(ls[1]),
            DataClientBusFrame::Stream(_),
            "{name}: a snapshot"
        );
    }
    // The keepalive's reply (the documented `public/test` answer: an object `result`).
    let pong = r#"{"jsonrpc":"2.0","id":9929,"result":{"version":"1.2.26"}}"#;
    assert_eq!(bus.frame_stream(pong), DataClientBusFrame::Control);
    assert_eq!(bus.frame_stream("not json"), DataClientBusFrame::Unnamed);
}

// ── on the engine: routing, the per-book re-seed, the paced subscribes ──────────────────────────

/// A `quote.{inst}` notification of `bid`.
fn quote(instrument: &str, bid: f64) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"subscription","params":{{"channel":"quote.{instrument}","data":{{"timestamp":1550658624149,"instrument_name":"{instrument}","best_bid_price":{bid},"best_bid_amount":40.0,"best_ask_price":{},"best_ask_amount":50.0}}}}}}"#,
        bid + 0.5
    )
}

/// **Frames route by their own channel**: two instruments' top of book on ONE shared connection (`2` a connection),
/// subscribed in one batched `public/subscribe` or two; each quote lands on its own symbol's holder alone, and a frame
/// of a channel nobody holds is dropped and counted, never routed.
#[test]
fn frames_route_by_their_own_channel() {
    let (engine, wire) = engine(2, &Arc::default());
    let (btc, usdc) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _a = hold(&engine, DataClientBusStream::Top(Symbol::new("BTCUSD.P")), &btc);
    let _b = hold(&engine, DataClientBusStream::Top(Symbol::new("BTCUSDC.P")), &usdc);
    wait_until("both channels subscribed", || {
        let sent = wire.conns().first().map(|c| c.sent().concat()).unwrap_or_default();
        sent.contains("quote.BTC-PERPETUAL") && sent.contains("quote.BTC_USDC-PERPETUAL")
    });
    assert_eq!(engine.connections().len(), 1, "one shared connection");
    let conn = wire.conns().remove(0);
    assert!(conn.sent().iter().all(|s| s.contains("public/subscribe")), "{:?}", conn.sent());
    conn.push(&quote("BTC_USDC-PERPETUAL", 2.0));
    conn.push(&quote("BTC-PERPETUAL", 1.0));
    conn.push(&quote("ETH-PERPETUAL", 9.0));
    wait_until("both quotes and the dropped frame", || {
        !btc.all().is_empty() && !usdc.all().is_empty() && engine.unroutable() == 1
    });
    assert_eq!((btc.all(), usdc.all()), (vec!["quote 1".to_string()], vec!["quote 2".to_string()]));
}

/// **A deribit gap is caught by `prev_change_id` and re-seeds only its book**: two books on ONE shared connection,
/// each seeded by its subscribe's `snapshot`; a change that skips one in BTC-PERPETUAL's chain opens THAT book's gap,
/// and after the depth row's 3 s backoff the engine re-subscribes that channel alone, in place (an unsubscribe and a
/// subscribe naming it, nothing else); its fresh snapshot seeds it live again. The other book is never told a gap,
/// never re-subscribed, and keeps folding; the connection is dialled once.
#[test]
fn a_gap_caught_by_the_change_chain_re_subscribes_only_its_book() {
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let (engine, wire) = engine(2, &clock);
    let (perp, usdc) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
    let _a = hold(&engine, DataClientBusStream::Book(Symbol::new("BTCUSD.P")), &perp);
    let _b = hold(&engine, DataClientBusStream::Book(Symbol::new("BTCUSDC.P")), &usdc);
    let (btc_channel, usdc_channel) = ("book.BTC-PERPETUAL.100ms", "book.BTC_USDC-PERPETUAL.100ms");
    wait_until("both books subscribed", || {
        let sent = wire.conns().first().map(|c| c.sent().concat()).unwrap_or_default();
        sent.contains(btc_channel) && sent.contains(usdc_channel)
    });
    let conn = wire.conns().remove(0);
    let (btc, other) = (lines(BTC_PERPETUAL), lines(BTC_USDC_PERPETUAL));
    for frame in [btc[0], btc[1], other[1], other[2]] {
        conn.push(frame);
    }
    wait_until("both books seeded", || {
        perp.all().contains(&"book 177146678834".to_string()) && usdc.all().len() >= 2
    });
    let before = conn.sent().len();
    conn.push(btc[3]); // its chain skips btc[2]
    wait_until("the gap", || perp.all().last().is_some_and(|l| l == "gap"));
    clock.fetch_add(3_000, Ordering::Relaxed);
    wait_until("the re-subscribe", || conn.sent().len() == before + 2);
    let resent: Vec<serde_json::Value> =
        conn.sent()[before..].iter().map(|s| serde_json::from_str(s).expect("JSON")).collect();
    assert_eq!(
        resent
            .iter()
            .map(|m| (m["method"].as_str(), m["params"]["channels"].clone()))
            .collect::<Vec<_>>(),
        [
            (Some("public/unsubscribe"), serde_json::json!([btc_channel])),
            (Some("public/subscribe"), serde_json::json!([btc_channel])),
        ],
        "its own channel alone, in place"
    );
    conn.push(btc[1]);
    wait_until("live again on its fresh snapshot", || {
        perp.all().ends_with(&[
            "gap".to_string(),
            "live".to_string(),
            "book 177146678834".to_string(),
        ])
    });
    conn.push(other[3]);
    wait_until("the other book folds on", || usdc.all().len() >= 3);
    assert!(!usdc.all().iter().any(|l| l == "gap"), "{:?}", usdc.all());
    assert!(!conn.sent().iter().any(|s| s.contains("unsubscribe") && s.contains(usdc_channel)));
    assert_eq!(wire.conns().len(), 1, "the connection was never dialled again");
}

/// **Every subscribe goes at deribit's subscribe rate** (a `public/subscribe` costs 3,000 credits of the 10,000 the
/// pool refills a second): twelve streams of one perpetual, a connection each today, send their twelve subscribes no
/// faster than 9 in any 3 s (the market-data row's `subscribe_pacing`, never the order socket's rate), one ENGINE-wide
/// gate across the connections.
#[test]
fn the_subscribes_go_at_the_venues_subscribe_rate() {
    let (engine, wire) = engine(1, &Arc::default());
    let symbol = Symbol::new("BTCUSD.P");
    let mut streams = vec![
        DataClientBusStream::Top(symbol),
        DataClientBusStream::Trades(symbol),
        DataClientBusStream::Book(symbol),
        DataClientBusStream::Mark(symbol),
    ];
    for word in ["1m", "3m", "5m", "10m", "15m", "30m", "1h", "2h"] {
        streams.push(DataClientBusStream::Bars(
            symbol,
            BarInterval::from_word(word).expect("an interval"),
        ));
    }
    let heard = Arc::new(Heard::default());
    let _leases: Vec<_> = streams.into_iter().map(|s| hold(&engine, s, &heard)).collect();
    let subscribes = || {
        let mut at: Vec<_> = wire
            .conns()
            .iter()
            .flat_map(|c| c.sent_at())
            .filter(|(_, s)| s.contains("public/subscribe"))
            .map(|(at, _)| at)
            .collect();
        at.sort();
        at
    };
    wait_until("every stream subscribed", || subscribes().len() == 12);
    assert_eq!(wire.conns().len(), 12, "a connection per stream today");
    let at = subscribes();
    for window in at.windows(10) {
        let span = window[9] - window[0];
        assert!(span >= Duration::from_millis(2_900), "10 subscribes inside {span:?}");
    }
}
