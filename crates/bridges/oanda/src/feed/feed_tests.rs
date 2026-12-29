//! oanda's half of the one market-data engine, driven through the REAL engine and its session client: the pure pieces
//! (the answered word, the candle cadence and fold, the REST first price), the rows' bounds, and the lanes over a
//! scripted wire (`vike_bridge_core::data_client::bus::testing`'s `FakeWire`, on a clock the test moves) or a loopback
//! OANDA host (the real dial's chunked GET and the real candles GET). No assertion here waits a fixed time: a
//! moment is the injected clock's, or a wait for what must come (bounded at 20 s).

use super::*;
use crate::feed::bar::seed::{
    BURST, COLLECT, MAX_PER_CALL, MAX_SEED_AGE_MS, PER_SYMBOL_FLOOR, Pace, Pending, REFILL,
    SEED_BOUND, WANT_TTL, market_state, seed_agent, seed_tick, serve,
};
use crate::feed::bar::{
    FALLBACK_PACE_MS, MAX_TAIL_COUNT, MIN_POLL, fold_candles_response, tail_count,
};
use crate::feed::tick::streaming_agent;
use crate::refusals::RefusalOandaSeedId;
use serde_json::json;
use std::assert_matches;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::time::Instant;
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::{DataClientBusDial, DataClientBusEnd};
use vike_bridge_core::data_client::bus::testing::{FakeWire, wait_until};
use vike_bridge_core::data_client::event::BarKline;
use vike_data::{
    DataClient, DataClientError, DataClientSink, DataClientSubscriptionId, RecordingSink, SinkCall,
};
use vike_log::loopback::redirecting_origin;
use vike_model::feed_status::DataClientConnectionState;
use vike_model::{StreamStatus, now_ms};
use vike_venues::session::MarketState;

/// The engine clock's start in the clocked suites (a whole minute, so candles line up).
const T0: i64 = 1_800_000_000_000;

/// A pricing-stream `HEARTBEAT` line.
const HEARTBEAT: &str = r#"{"type":"HEARTBEAT","time":"1800000000.000000000"}"#;

/// A two-sided `PRICE` line of `instrument` at `at_ms` (epoch ms, a whole second), both sides at `price`.
fn price_line(instrument: &str, at_ms: i64, price: &str) -> String {
    json!({
        "type": "PRICE", "time": format!("{}.000000000", at_ms / 1000), "instrument": instrument,
        "bids": [{"price": price, "liquidity": 1_000_000}], "asks": [{"price": price, "liquidity": 1_000_000}],
    })
    .to_string()
}

fn config_on(base: &str) -> OandaConfig {
    OandaConfig {
        api_token: vike_model::secret::Secret::new("tok".to_string()),
        account_id: "acct-1".to_string(),
        rest_base: base.to_string(),
        stream_base: base.to_string(),
    }
}

/// The engine of `config`'s account over `dial`, on a clock the test moves (from [`T0`]), and that clock.
fn clocked(
    config: OandaConfig,
    dial: DataClientBusDial,
) -> (Arc<DataClientBusEngine<OandaBus>>, Arc<AtomicI64>) {
    let clock = Arc::new(AtomicI64::new(T0));
    let now = Arc::clone(&clock);
    let engine = DataClientBusEngine::with_dial(
        OandaBus::new(config),
        engine_row_for_tests(),
        dial,
        Arc::new(move || now.load(Ordering::SeqCst)),
    )
    .expect("the engine serves oanda's row");
    (Arc::new(engine), clock)
}

/// The engine of `config`'s account over the venue's REAL dial, on the wall clock.
fn real(config: OandaConfig) -> Arc<DataClientBusEngine<OandaBus>> {
    Arc::new(engine(config, engine_row_for_tests()).expect("the engine serves oanda's row"))
}

fn advance(clock: &AtomicI64, ms: i64) {
    clock.fetch_add(ms, Ordering::SeqCst);
}

/// A session client of `engine` writing to `sink`.
fn client_of(
    engine: &Arc<DataClientBusEngine<OandaBus>>,
    sink: &Arc<RecordingSink>,
) -> DataClientBusClient<OandaBus> {
    DataClientBusClient::new(Arc::clone(engine), Arc::clone(sink) as Arc<dyn DataClientSink>, || {})
}

/// The statuses `sink` was told on `stream` (`quotes`, an interval) for `symbol`.
fn statuses(sink: &RecordingSink, symbol: &str, stream: &str) -> Vec<StreamStatus> {
    sink.stream_statuses()
        .into_iter()
        .filter(|(_, s, word, _)| s == symbol && word == stream)
        .map(|(.., status)| status)
        .collect()
}

// --- what a failed open or poll says -------------------------------------------------------------------------------

/// **A gap OANDA ANSWERED is no gap** (decision 0336): a 4xx on an open or a poll (an unknown instrument, a refused
/// token, a throttle) is an answered end, which the engine says as `Stale` (the node's connection dead-man never counts
/// it), while a dial or timeout (`0`), a 5xx or an ended stream is a transport end, the `GapStart` it counts. Both
/// stamps keep the gap's instant, and the same `Live` closes either.
#[test]
fn a_gap_oanda_answered_with_a_4xx_is_said_as_stale_and_a_transport_one_stays_a_gap() {
    let gap = StreamStatus::GapStart { at_timestamp_ms: 7 };
    for http in [400, 401, 403, 404, 429] {
        let end = answered_says("refused".into(), http).end;
        assert_eq!(end, DataClientBusEnd::Answered, "{http}");
        assert_eq!(end.says(gap), StreamStatus::Stale { newest_data_timestamp_ms: 7, now_ms: 7 });
    }
    for http in [0, 500, 502, 503] {
        let end = answered_says("down".into(), http).end;
        assert_eq!(end, DataClientBusEnd::Transport, "{http}");
        assert_eq!(end.says(gap), gap, "{http}");
    }
    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(7) };
    assert_eq!(answered_says("refused".into(), 400).end.says(live), live, "only a gap is re-said");
}

// --- the connection bounds: the market row's, observed where they take effect -------------------------------------

/// The bounds `streaming_agent` builds are the market lane's row, each a parameter of
/// `crates/vike-transport/src/http.rs`'s `stream_agent` — observed on the BUILT agent (`agent.config().timeouts()`). `connect` and `recv_response` are both
/// 10 s today and are two facts: the dial and the wait for the response head. The per-read bound is the
/// idle bound the shared pump's watchdog judges (the pump row's `idle_threshold` and `read_timeout`), so the
/// first read that waits it out ends the session.
#[test]
fn the_streaming_agent_carries_the_market_rows_bounds() {
    let agent = streaming_agent();
    let timeouts = agent.config().timeouts();
    assert_eq!(timeouts.connect, Some(Duration::from_secs(10)), "the dial bound");
    assert_eq!(timeouts.recv_response, Some(Duration::from_secs(10)), "the response-head wait");
    assert_eq!(timeouts.recv_body, None, "a recv_body budget would cap the whole body");
    let read_idle = agent.config().timeout_per_read();
    assert_eq!(read_idle, Some(Duration::from_secs(20)), "the idle bound per read");
    assert!(!agent.config().http_status_as_error(), "a rejected open is classified by its status");
    let pump = vike_bridge_core::websocket_session::spec::row(VENUE.word());
    assert_eq!(pump.idle_threshold, read_idle, "the pump's watchdog is the agent's per-read bound");
    assert_eq!(Some(pump.read_timeout), read_idle, "and so is its read");
    assert_eq!(pump.connect_timeout, timeouts.connect, "the pump row states the agent's dial");
}

/// The pricing stream and the bars poll both wait the market row's fixed 3 s after a failure, the wait the lanes took
/// before the engine (the quote pump's ladder, the bar thread's `POLL_RETRY`): every class's session is the row's,
/// and the row is a FIXED wait, so a row that started to grow fails here rather than silently doing only its first
/// step. A poll's read tick is the stop check between polls, and the quotes keep the row's idle bound.
#[test]
fn the_pricing_stream_and_the_bar_poll_wait_the_market_rows_fixed_three_seconds() {
    let bus = OandaBus::new(config_on("http://127.0.0.1:9"));
    let three = Duration::from_secs(3);
    for class in [MarketDataClass::Top, MarketDataClass::BarsMark] {
        let opts = bus.session(class, "");
        assert_eq!(
            (opts.backoff.initial, opts.backoff.max),
            (three, three),
            "{class:?}: a fixed 3 s"
        );
    }
    assert!(vike_venues::venue_timings::OANDA.market().reconnect().is_fixed());
    let bars = bus.session(MarketDataClass::BarsMark, BARS_ROUTE);
    assert_eq!(bars.read_timeout, vike_utility::poller::STOP_POLL_SLICE, "a poll's stop check");
    let quotes = bus.session(MarketDataClass::Top, QUOTES_ROUTE);
    let pump = vike_bridge_core::websocket_session::spec::row(VENUE.word());
    assert_eq!(quotes.idle_threshold, pump.idle_threshold, "the pricing stream's idle bound");
    assert!(bus.polls(BARS_ROUTE) && !bus.polls(QUOTES_ROUTE));
}

// --- the bar half's pure pieces ------------------------------------------------------------------------------------

#[test]
fn bar_poll_cadence_clamps_to_the_declared_window() {
    assert_eq!(bar_poll_cadence(60_000), MIN_POLL); // 1m → floor
    assert_eq!(bar_poll_cadence(300_000), Duration::from_secs(25)); // 5m → interval/12
    assert_eq!(bar_poll_cadence(3_600_000), MAX_POLL); // 1h+ → ceiling
    assert_eq!(bar_poll_cadence(FALLBACK_PACE_MS), MAX_POLL);
}

#[test]
fn tail_count_covers_the_outage_and_capabilities() {
    assert_eq!(tail_count(0, 60_000), 2); // steady state: boundary + forming
    assert_eq!(tail_count(60_000, 60_000), 3);
    assert_eq!(tail_count(10 * 60_000, 60_000), 12);
    assert_eq!(tail_count(i64::MAX / 2, 60_000), MAX_TAIL_COUNT); // capped
    assert_eq!(tail_count(-5, 60_000), 2, "clock skew never underflows");
}

#[test]
fn fold_candles_emits_only_closes_past_the_watermark() {
    let v: Value = serde_json::from_str(
        r#"{"candles": [
                {"complete": true,  "volume": 1, "time": "60.0",
                 "mid": {"o": "1", "h": "1", "l": "1", "c": "1.1"}},
                {"complete": true,  "volume": 1, "time": "120.0",
                 "mid": {"o": "1", "h": "1", "l": "1", "c": "1.2"}},
                {"complete": false, "volume": 1, "time": "180.0",
                 "mid": {"o": "1", "h": "1", "l": "1", "c": "1.3"}}
            ]}"#,
    )
    .unwrap();
    // seed shape: everything complete is fresh, watermark advances to the newest close
    let (fresh, forming, last) = fold_candles_response(&v, 0);
    assert_eq!(fresh.len(), 2);
    assert_eq!(last, 120_000);
    assert_eq!(forming.as_ref().map(|b| b.timestamp), Some(180_000));
    // steady state: nothing new past the watermark → no closes, watermark holds
    let (fresh, _, last) = fold_candles_response(&v, 120_000);
    assert!(fresh.is_empty());
    assert_eq!(last, 120_000);
    // one candle closed since
    let (fresh, _, last) = fold_candles_response(&v, 60_000);
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].close, 1.2);
    assert_eq!(last, 120_000);
}

/// **The boundary, on one frame.** Past the cursor (minute 0 here), an answer that follows a failed poll is split at
/// its newest close: none or one is no fill (the one is the live close), two are a fill of one and the live close,
/// four a fill of three; with no failed poll before it every close is a close, as ever. A stream's first frame
/// follows the same rule from its poll's start, and with no start hands no close and no fill.
#[test]
fn a_frame_after_a_failed_poll_is_split_at_its_newest_close() {
    const M: i64 = 60_000;
    // What the frame of `closed` hands through a cursor that stands at `last`, started from `from`; and the cursor.
    let hands = |last: Option<i64>, from: Option<i64>, missed: bool, closed: &[i64]| {
        let cursor = BarCursor::default();
        if let Some(last) = last {
            cursor.last.store(last, Ordering::Relaxed);
        }
        let body: Value = serde_json::from_str(&answer(closed, None).1).unwrap();
        let mut out = Vec::new();
        bars_frame(&cursor, from, missed, &body, &mut |event, _| {
            out.push(match event {
                DataClientEvent::BarFill(bars) => {
                    let minutes: Vec<i64> = bars.iter().map(|b| b.timestamp / M).collect();
                    format!("fill {minutes:?}")
                }
                DataClientEvent::Bar(BarKline { bar, .. }) => {
                    format!("close {}", bar.timestamp / M)
                }
                other => format!("{other:?}"),
            });
        });
        (out, cursor.last())
    };
    let past = |missed, closed: &[i64]| hands(Some(0), None, missed, closed).0;
    assert!(past(true, &[]).is_empty(), "nothing closed: nothing");
    assert_eq!(past(true, &[M]), ["close 1"], "one period ended: the live close, no fill");
    assert_eq!(past(true, &[M, 2 * M]), ["fill [1]", "close 2"], "one period missed");
    assert_eq!(past(true, &[M, 2 * M, 3 * M, 4 * M]), ["fill [1, 2, 3]", "close 4"], "three");
    assert_eq!(past(false, &[M, 2 * M, 3 * M]), ["close 1", "close 2", "close 3"], "as ever");
    // A stream whose first poll failed: the same split from the start its poll chose.
    assert_eq!(hands(None, Some(0), true, &[M, 2 * M]).0, ["fill [1]", "close 2"]);
    // With no start: no close, no fill, the cursor alone.
    assert_eq!(hands(None, None, true, &[M, 2 * M]), (Vec::new(), Some(2 * M)));
}

// --- refusals and lifecycle (nothing dialled) ----------------------------------------------------------------------

/// A client of an engine that dials nothing (a [`FakeWire`]) and a REST host on port 9 that is never asked.
fn quiet_client() -> (DataClientBusClient<OandaBus>, Arc<FakeWire>) {
    let wire = FakeWire::new();
    let (engine, _clock) = clocked(config_on("http://127.0.0.1:9"), wire.dial());
    (client_of(&engine, &Arc::new(RecordingSink::default())), wire)
}

#[test]
fn capabilities_refusals_stay_in_lockstep_with_the_declared_table() {
    let (mut client, wire) = quiet_client();
    for err in [
        client.subscribe_trades(Symbol::new("eurusd")).unwrap_err(),
        client.subscribe_book(Symbol::new("eurusd")).unwrap_err(),
        client.subscribe_depth(Symbol::new("eurusd")).unwrap_err(),
    ] {
        assert_matches!(err, DataClientError::Unsupported(_), "{err}");
    }
    assert!(wire.conns().is_empty(), "nothing dialled");
}

#[test]
fn an_interval_without_a_granularity_is_refused_before_anything_is_asked() {
    let (mut client, wire) = quiet_client();
    let seven_seconds = BarInterval::from_word("7s").expect("an interval");
    let err = client.subscribe_bars(Symbol::new("eurusd"), seven_seconds).unwrap_err();
    let refusal =
        RefusalOandaFeed::NoGranularity { symbol: "eurusd".into(), interval: "7s".into() };
    assert_matches!(err, DataClientError::Subscribe(ref m) if *m == refusal.carried());
    assert!(wire.conns().is_empty() && client.held() == 0);
}

/// **A stream asks only a name its kept row names** (decision 0290): the old wire spelling `EUR_USD` and a name the
/// list carries no row of are refused in the translator's words before anything is asked, quotes and bars alike;
/// nothing is dialled under a guessed instrument.
#[test]
fn a_name_with_no_kept_row_is_refused_before_anything_is_asked() {
    crate::test_support::kept_list_for_tests();
    let (mut client, wire) = quiet_client();
    for name in ["EUR_USD", "NOPEUSD"] {
        let why = crate::names::wire_name(name).expect_err(name);
        for (err, subject) in [
            (client.subscribe_quotes(Symbol::new(name)).unwrap_err(), format!("{name} quotes")),
            (
                client.subscribe_bars(Symbol::new(name), one_minute()).unwrap_err(),
                format!("{name}@1m"),
            ),
        ] {
            let refusal = RefusalOandaFeed::NotKept { subject, why: why.clone() };
            assert_matches!(err, DataClientError::Subscribe(ref m) if *m == refusal.carried());
        }
    }
    assert!(wire.conns().is_empty(), "nothing dialled");
}

#[test]
fn unsubscribe_of_an_unknown_id_is_a_noop() {
    let (mut client, _wire) = quiet_client();
    client.unsubscribe(DataClientSubscriptionId(41));
    client.begin_shutdown();
    client.shutdown();
}

/// **A 3xx on the credentialed pricing-stream open surfaces as a response and the `Location` is
/// never dialled.** ureq strips the Bearer token on a redirect, so this is defence in depth: no
/// redirect is followed from a credentialed open at all.
///
/// MUTATION PROOF: end `crates/vike-transport/src/http.rs`'s `stream_agent` in `agent_following(_, 10)` instead of
/// `agent_no_redirect` — the 302 is followed.
#[test]
fn the_pricing_stream_agent_never_follows_a_redirect() {
    let (base, target_hits) = redirecting_origin();
    let response = streaming_agent()
        .get(&format!("{base}/v3/accounts/101-004-1234567-001/pricing/stream"))
        .header("Authorization", "Bearer test-token")
        .call();
    assert_eq!(target_hits.load(Ordering::SeqCst), 0, "the target was dialled");
    assert_eq!(response.expect("a 302 is a response").status().as_u16(), 302);
}

/// **A frame names its own stream**: a `PRICE` line its instrument's, a bars poll's frame the name on its first line,
/// a `HEARTBEAT` the connection's (no stream's data), and anything else no stream's (dropped and counted, never
/// handed to another).
#[test]
fn a_frame_names_its_stream_and_a_heartbeat_is_the_connections() {
    let bus = OandaBus::new(config_on("http://127.0.0.1:9"));
    let price = price_line("EUR_USD", T0, "1.10000");
    assert_eq!(bus.frame_stream(&price), DataClientBusFrame::Stream("EUR_USD".into()));
    assert_eq!(bus.frame_stream(HEARTBEAT), DataClientBusFrame::Control);
    let polled = "EUR_USD@1m\n{\"candles\":[]}";
    assert_eq!(bus.frame_stream(polled), DataClientBusFrame::Stream("EUR_USD@1m".into()));
    for line in ["not json", r#"{"type":"UNKNOWN"}"#, ""] {
        assert_eq!(bus.frame_stream(line), DataClientBusFrame::Unnamed, "{line:?}");
    }
}

// --- the quote streams on a scripted wire --------------------------------------------------------------------------

/// **Heartbeats keep the pricing stream alive, and a quote stream with no price ages to ONE `Stale`** behind them
/// (300 s, the weekend's accurate "no fresh price"), closed by the next price's `Live`; the connection is never
/// re-dialled. The stream asked is the pair's kept-row instrument on the account's pricing stream.
#[test]
fn heartbeats_keep_transport_alive_but_age_to_stale_once() {
    crate::test_support::kept_list_for_tests();
    let wire = FakeWire::new();
    let (engine, clock) = clocked(config_on("http://127.0.0.1:9"), wire.dial());
    let sink = Arc::new(RecordingSink::default());
    let mut client = client_of(&engine, &sink);
    client.subscribe_quotes(Symbol::new("EURUSD")).expect("held");
    wait_until("the dial", || !wire.conns().is_empty());
    let conn = Arc::clone(&wire.conns()[0]);
    assert!(
        conn.url.ends_with("/v3/accounts/acct-1/pricing/stream?instruments=EUR_USD"),
        "{}",
        conn.url
    );
    conn.push(&price_line("EUR_USD", T0, "1.30000"));
    wait_until("the price", || sink.quotes().len() == 1);
    assert_eq!(sink.quotes()[0].1, "EURUSD", "labelled with the subscription's user name");
    advance(&clock, 301_000);
    conn.push(HEARTBEAT);
    let stale = StreamStatus::Stale { newest_data_timestamp_ms: T0, now_ms: T0 + 301_000 };
    wait_until("the stale price", || statuses(&sink, "EURUSD", "quotes") == [stale]);
    advance(&clock, 99_000);
    conn.push(HEARTBEAT);
    conn.push(&price_line("EUR_USD", T0 + 400_000, "1.30100"));
    wait_until("the fresh price", || sink.quotes().len() == 2);
    let said = statuses(&sink, "EURUSD", "quotes");
    assert_matches!(
        said.as_slice(),
        [StreamStatus::Stale { .. }, StreamStatus::Live { gap_started_timestamp_ms: Some(_) }],
        "an open stale episode is not re-disclosed; a fresh price closes it"
    );
    assert_eq!(wire.conns().len(), 1, "a heartbeating stream is never re-dialled");
}

/// **After a drop, a quote stream's gap closes at its first PRICE, never at a heartbeat** (a behaviour of the engine:
/// a heartbeat is the connection's frame, no stream's data). The drop is one `GapStart`, the reopened body's heartbeat
/// says the session `Connected` and leaves the gap open, and the pair's price (OANDA replays it on an open) says `Live`.
#[test]
fn a_reopened_streams_first_price_closes_its_gap_and_a_heartbeat_does_not() {
    crate::test_support::kept_list_for_tests();
    let wire = FakeWire::new();
    let (engine, _clock) = clocked(config_on("http://127.0.0.1:9"), wire.dial());
    let sink = Arc::new(RecordingSink::default());
    let mut client = client_of(&engine, &sink);
    client.subscribe_quotes(Symbol::new("EURUSD")).expect("held");
    wait_until("the dial", || !wire.conns().is_empty());
    wire.conns()[0].push(&price_line("EUR_USD", T0, "1.30000"));
    wait_until("the price", || sink.quotes().len() == 1);
    wire.conns()[0].reset();
    wait_until("the drop", || client.status().state == DataClientConnectionState::Error);
    wait_until("the redial", || wire.conns().len() == 2);
    wire.conns()[1].push(HEARTBEAT);
    wait_until("the reopened session", || {
        client.status().state == DataClientConnectionState::Connected
    });
    assert_matches!(
        statuses(&sink, "EURUSD", "quotes").as_slice(),
        [StreamStatus::GapStart { .. }]
    );
    wire.conns()[1].push(&price_line("EUR_USD", T0, "1.30000"));
    wait_until("the price after", || sink.quotes().len() == 2);
    assert_matches!(
        statuses(&sink, "EURUSD", "quotes").as_slice(),
        [StreamStatus::GapStart { .. }, StreamStatus::Live { gap_started_timestamp_ms: Some(_) }]
    );
}

/// **Releasing one quote key re-opens the account's one pricing stream without it, and no other key hears a word**
/// (decision 0193 verdict 3: the reading of `unsubscribe` that makes OANDA a `Sharing::Shared` row of the datahub's
/// broker). Two pairs share the one stream (the second's join re-opened it, make before break); the first is let go
/// and the stream is re-opened carrying the second alone, whose quotes never stopped and whose stream said nothing;
/// a late price of the released pair is no stream's. The REST first-price lane is not a stream and is not touched.
#[test]
fn releasing_one_quote_key_reopens_the_stream_without_it_and_no_other_key_hears_a_word() {
    crate::test_support::kept_list_for_tests();
    let wire = FakeWire::new();
    let (engine, _clock) = clocked(config_on("http://127.0.0.1:9"), wire.dial());
    let sink = Arc::new(RecordingSink::default());
    let mut client = client_of(&engine, &sink);
    let first = client.subscribe_quotes(Symbol::new("EURUSD")).expect("held");
    wait_until("the first dial", || wire.conns().len() == 1);
    let _second = client.subscribe_quotes(Symbol::new("USDJPY")).expect("held");
    wait_until("the reopen with both", || wire.conns().len() == 2);
    let both = Arc::clone(&wire.conns()[1]);
    assert!(both.url.ends_with("instruments=EUR_USD,USD_JPY"), "{}", both.url);
    both.push(&price_line("USD_JPY", T0, "150.000"));
    wait_until("USDJPY's quote", || sink.quotes().iter().any(|(_, s, _)| s == "USDJPY"));
    let eurusd = || sink.quotes().iter().filter(|(_, s, _)| s == "EURUSD").count();
    both.push(&price_line("EUR_USD", T0, "1.30000"));
    wait_until("EURUSD's quote", || eurusd() == 1);

    client.unsubscribe(first);
    wait_until("the reopen without it", || wire.conns().len() == 3);
    let alone = Arc::clone(&wire.conns()[2]);
    assert!(alone.url.ends_with("instruments=USD_JPY"), "{}", alone.url);
    alone.push(&price_line("EUR_USD", T0, "1.30100"));
    alone.push(&price_line("USD_JPY", T0, "150.100"));
    let usdjpy = || sink.quotes().iter().filter(|(_, s, _)| s == "USDJPY").count();
    wait_until("USDJPY on the new stream", || usdjpy() == 2);
    assert_eq!(eurusd(), 1, "the released pair's price is no stream's");
    assert_eq!(engine.unroutable(), 1);
    assert!(statuses(&sink, "USDJPY", "quotes").is_empty(), "the other key heard no word");
    assert_eq!(engine.connections().len(), 1, "one pricing stream for the account");
}

// --- the REST first price (`seed`): a new pair is priced without waiting for the stream open ----

/// The clock every pure seed test judges against, epoch ms.
const NOW_MS: i64 = 1_700_000_000_000;

/// One entry of OANDA's REST pricing reply, as the practice REST host shapes it: the stream's `PRICE`
/// frame, here WITHOUT a `type` (the field is the stream's marker and the REST copy need not carry it).
fn rest_price(instrument: &str, time_ms: i64, tradeable: bool) -> Value {
    json!({
        "instrument": instrument,
        "time": format!("{}.{:09}", time_ms / 1000, (time_ms % 1000) * 1_000_000),
        "bids": [{"price": "1.09000", "liquidity": 10_000_000}],
        "asks": [{"price": "1.09010", "liquidity": 10_000_000}],
        "closeoutBid": "1.08990", "closeoutAsk": "1.09020",
        "status": if tradeable { "tradeable" } else { "non-tradeable" },
        "tradeable": tradeable,
    })
}

fn reply_of(entries: Vec<Value>) -> Value {
    json!({ "prices": entries })
}

/// **The tick a REST price seeds is the venue's own**: relabelled to the subscription, stamped with
/// the receive time, and its `ts` is the venue's `time` (so it is never made to look newer).
#[test]
fn a_tradeable_fresh_rest_price_seeds_a_tick_with_the_venues_own_time() {
    let quote = seed_tick(&rest_price("EUR_USD", NOW_MS - 1_500, true), "eurusd", NOW_MS)
        .expect("a tradeable, two-sided, fresh price seeds");
    assert_eq!(quote.symbol, "eurusd", "relabelled to the subscription's series");
    assert_eq!(quote.timestamp, NOW_MS - 1_500, "the venue's own time, not the receive time");
    assert_eq!(quote.local_timestamp, NOW_MS, "receive time stamped");
    assert_eq!((quote.bid, quote.ask), (1.09, 1.0901));
    assert_eq!((quote.bid_size, quote.ask_size), (10_000_000.0, 10_000_000.0));
    // A copy that does carry the stream's `type` decodes the same.
    let mut typed = rest_price("EUR_USD", NOW_MS - 1_500, true);
    typed["type"] = json!("PRICE");
    assert_eq!(seed_tick(&typed, "eurusd", NOW_MS), Ok(quote));
}

/// **No seed rather than a made-up one**: a market the venue marks closed, a one-sided or crossed
/// price, a price whose venue time is past the age bound (or in the future), and anything that is not
/// an entry each feed NOTHING.
#[test]
fn a_closed_one_sided_crossed_or_stale_price_seeds_nothing() {
    let refused = |entry: Value| seed_tick(&entry, "eurusd", NOW_MS).expect_err("no seed").id();
    assert_eq!(refused(rest_price("EUR_USD", NOW_MS, false)), RefusalOandaSeedId::NotTradeable);
    // The flag is the verdict; the status word decides only where the flag is absent.
    let mut no_flag = rest_price("EUR_USD", NOW_MS, true);
    no_flag.as_object_mut().unwrap().remove("tradeable");
    assert!(seed_tick(&no_flag, "eurusd", NOW_MS).is_ok(), "status `tradeable` stands in");
    no_flag["status"] = json!("non-tradeable");
    assert_eq!(refused(no_flag.clone()), RefusalOandaSeedId::NotTradeable);
    no_flag.as_object_mut().unwrap().remove("status");
    let neither = refused(no_flag);
    assert_eq!(neither, RefusalOandaSeedId::NotTradeable, "neither flag nor status: not tradeable");

    let mut one_sided = rest_price("EUR_USD", NOW_MS, true);
    one_sided["asks"] = json!([]);
    assert_eq!(refused(one_sided), RefusalOandaSeedId::OneSided);
    let mut crossed = rest_price("EUR_USD", NOW_MS, true);
    crossed["bids"] = json!([{"price": "1.09100", "liquidity": 1}]);
    assert_eq!(refused(crossed), RefusalOandaSeedId::Crossed);
    let mut zero = rest_price("EUR_USD", NOW_MS, true);
    zero["bids"] = json!([{"price": "0", "liquidity": 1}]);
    assert_eq!(refused(zero), RefusalOandaSeedId::Crossed);

    // The age bound is the venue's time against ours: the edge stands, past it does not.
    assert!(seed_tick(&rest_price("EUR_USD", NOW_MS - MAX_SEED_AGE_MS, true), "x", NOW_MS).is_ok());
    let stale = refused(rest_price("EUR_USD", NOW_MS - MAX_SEED_AGE_MS - 1, true));
    assert_eq!(stale, RefusalOandaSeedId::Stale);
    assert_eq!(refused(rest_price("EUR_USD", NOW_MS + 6_000, true)), RefusalOandaSeedId::Stale);
    let mut no_time = rest_price("EUR_USD", NOW_MS, true);
    no_time.as_object_mut().unwrap().remove("time");
    let untimed = refused(no_time);
    assert_eq!(untimed, RefusalOandaSeedId::Stale, "an unparseable time is no fresh time");
    assert_eq!(refused(json!("EUR_USD")), RefusalOandaSeedId::NotAnObject);
    assert_eq!(refused(Value::Null), RefusalOandaSeedId::NotAnObject);
}

/// The market state a price frame states: the `tradeable` flag is the verdict whatever the `status` word says, the
/// word (an exact match) stands in only where no flag is stated, a flag that is no boolean is no flag, and a frame
/// that states neither is not known.
#[test]
fn a_price_frame_reads_as_its_market_state() {
    for (frame, state) in [
        (json!({"tradeable": true}), MarketState::Open),
        (json!({"tradeable": true, "status": "non-tradeable"}), MarketState::Open),
        (json!({"status": "tradeable"}), MarketState::Open),
        (json!({"tradeable": "false", "status": "tradeable"}), MarketState::Open),
        (json!({"tradeable": false}), MarketState::Closed),
        (json!({"tradeable": false, "status": "tradeable"}), MarketState::Closed),
        (json!({"status": "non-tradeable"}), MarketState::Closed),
        (json!({"status": "invalid"}), MarketState::Closed),
        (json!({"status": "halted"}), MarketState::Closed),
        (json!({"status": ""}), MarketState::Closed),
        (json!({"status": "Tradeable"}), MarketState::Closed),
        (json!({"status": " tradeable"}), MarketState::Closed),
        (json!({"tradeable": null, "status": "non-tradeable"}), MarketState::Closed),
        (json!({}), MarketState::Unknown),
        (json!({"tradeable": "true"}), MarketState::Unknown),
        (json!({"tradeable": null, "status": 1}), MarketState::Unknown),
        (json!("tradeable"), MarketState::Unknown),
    ] {
        assert_eq!(market_state(&frame), state, "{frame}");
    }
}

/// The first price is refused unless the frame's market state is open: an explicit `false` beats a `tradeable`
/// status, an explicit `true` a `non-tradeable` one, and a status that is not exactly `tradeable` or a flag that is
/// no boolean opens nothing (flag `false`, status `non-tradeable` and neither stated are
/// `a_closed_one_sided_crossed_or_stale_price_seeds_nothing`'s).
#[test]
fn a_first_price_is_seeded_only_by_a_frame_whose_market_state_is_open() {
    let edited = |tradeable: Value, status: Value| {
        let mut entry = rest_price("EUR_USD", NOW_MS, true);
        entry["tradeable"] = tradeable;
        entry["status"] = status;
        seed_tick(&entry, "eurusd", NOW_MS).map_err(|why| why.id())
    };
    assert!(edited(json!(true), json!("non-tradeable")).is_ok(), "the flag is the verdict");
    for (tradeable, status) in [
        (json!(false), json!("tradeable")),
        (Value::Null, json!("Tradeable")),
        (Value::Null, json!(" tradeable")),
        (Value::Null, json!("invalid")),
        (json!("true"), Value::Null),
    ] {
        let said = edited(tradeable.clone(), status.clone());
        assert_eq!(said, Err(RefusalOandaSeedId::NotTradeable), "{tradeable} / {status}");
    }
}

/// The pacing alone, on injected instants: the bucket (burst, then one per refill) and the per-pair
/// floor, and a refused take spends and stamps nothing.
#[test]
fn the_pace_is_a_bucket_and_a_per_pair_floor() {
    let t0 = Instant::now();
    let mut pace = Pace::new(t0);
    let one = ["EUR_USD".to_string()];
    for n in 0..BURST as usize {
        assert!(pace.take(&[format!("P{n}")], t0), "burst request {n}");
    }
    assert!(!pace.take(&one, t0), "the bucket is empty");
    assert!(!pace.asked_lately("EUR_USD", t0), "a refused take stamps nothing");
    assert!(!pace.take(&one, t0 + REFILL / 2), "half a refill is not a token");
    assert!(pace.take(&one, t0 + REFILL), "one token per refill");
    assert!(pace.asked_lately("EUR_USD", t0 + REFILL), "the pair is stamped");
    assert!(
        pace.asked_lately("EUR_USD", t0 + REFILL + PER_SYMBOL_FLOOR - Duration::from_millis(1))
    );
    assert!(!pace.asked_lately("EUR_USD", t0 + REFILL + PER_SYMBOL_FLOOR), "the floor ends");
    // A long idle never banks more than the burst.
    let mut idle = Pace::new(t0);
    let later = t0 + Duration::from_secs(3600);
    let spent = (0..10).take_while(|n| idle.take(&[format!("Q{n}")], later)).count();
    assert_eq!(spent, BURST as usize);
}

/// An ask of `instrument` labelled `series`, and where its tick goes.
fn want(instrument: &str, series: &str) -> (Want, std::sync::mpsc::Receiver<TickQuote>) {
    let (reply, answer) = channel();
    (Want { instrument: instrument.to_string(), series: series.to_string(), reply }, answer)
}

fn ask(instrument: &str, series: &str, since: Instant) -> Pending {
    Pending { since, want: want(instrument, series).0 }
}

/// One pass of [`serve`]: the instruments its single request named (`None`: no request was made)
/// and the ticks it emitted, as `(series, tick)`.
fn pass(
    pending: &mut Vec<Pending>,
    pace: &mut Pace,
    now: Instant,
    reply: Result<Value, String>,
) -> (Option<Vec<String>>, Vec<(String, TickQuote)>) {
    let (mut requested, mut ticks) = (None, Vec::new());
    serve(
        pending,
        pace,
        now,
        || NOW_MS,
        |instruments| {
            requested = Some(instruments.to_vec());
            reply
        },
        |want, quote| ticks.push((want.series.clone(), quote)),
    );
    (requested, ticks)
}

/// **A new pair whose stream is silent gets its first tick from ONE REST read.** The pass is all it
/// takes: no stream is involved anywhere.
#[test]
fn a_new_pair_with_a_silent_stream_is_seeded_by_one_rest_read() {
    let t0 = Instant::now();
    let mut pace = Pace::new(t0);
    let mut pending = vec![ask("USD_JPY", "USDJPY", t0)];
    let reply = Ok(reply_of(vec![rest_price("USD_JPY", NOW_MS - 300, true)]));
    let (requested, ticks) = pass(&mut pending, &mut pace, t0, reply);
    assert_eq!(requested, Some(vec!["USD_JPY".to_string()]));
    assert_eq!(ticks.len(), 1);
    assert_eq!(ticks[0].0, "USDJPY");
    assert_eq!(ticks[0].1.timestamp, NOW_MS - 300, "stamped with the venue's own time");
    assert!(pending.is_empty(), "the ask is served");
}

/// **A market the venue marks closed seeds nothing**, a reply with no entry for the pair seeds
/// nothing, and a stale-timed price seeds nothing: the order is refused in words as before.
#[test]
fn a_closed_missing_or_stale_pair_is_not_seeded() {
    for (name, entry) in [
        ("closed", rest_price("EUR_USD", NOW_MS, false)),
        ("other pair", rest_price("GBP_USD", NOW_MS, true)),
        ("stale", rest_price("EUR_USD", NOW_MS - MAX_SEED_AGE_MS - 1_000, true)),
    ] {
        let t0 = Instant::now();
        let mut pending = vec![ask("EUR_USD", "EURUSD", t0)];
        let (requested, ticks) =
            pass(&mut pending, &mut Pace::new(t0), t0, Ok(reply_of(vec![entry])));
        assert!(requested.is_some(), "{name}: the read was made");
        assert!(ticks.is_empty(), "{name}: nothing may be seeded");
    }
}

/// **A failed read seeds nothing and is not retried**: the pair is held off for the floor, so a
/// venue that is down costs one request, not a loop; past the floor the pair may be asked again.
#[test]
fn a_failed_rest_read_seeds_nothing_and_is_not_repeated_inside_the_floor() {
    let t0 = Instant::now();
    let mut pace = Pace::new(t0);
    let mut pending = vec![ask("EUR_USD", "EURUSD", t0)];
    let (requested, ticks) = pass(&mut pending, &mut pace, t0, Err("HTTP 503".into()));
    assert!(requested.is_some() && ticks.is_empty());

    let soon = t0 + Duration::from_secs(1);
    let mut again = vec![ask("EUR_USD", "EURUSD", soon)];
    let (requested, _) = pass(&mut again, &mut pace, soon, Ok(reply_of(vec![])));
    assert_eq!(requested, None, "inside the floor: no second request");
    assert!(again.is_empty(), "the ask is dropped, the stream prices the pair");

    let after = t0 + PER_SYMBOL_FLOOR;
    let mut later = vec![ask("EUR_USD", "EURUSD", after)];
    let ok = Ok(reply_of(vec![rest_price("EUR_USD", NOW_MS, true)]));
    let (requested, ticks) = pass(&mut later, &mut pace, after, ok);
    assert!(requested.is_some() && ticks.len() == 1, "past the floor the pair is asked again");
}

/// **A burst of new pairs costs ONE combined request**: distinct instruments in ask order, a pair
/// asked twice named once (and seeded under both labels), at most [`MAX_PER_CALL`] per request, the
/// rest served by the next one, and a name that is no instrument never reaches the query.
#[test]
fn a_burst_of_new_pairs_is_one_combined_request() {
    let t0 = Instant::now();
    let mut pace = Pace::new(t0);
    let names = ["EUR_USD", "GBP_USD", "NZD_USD", "USD_JPY", "AUD_USD"];
    let mut pending: Vec<Pending> = names.iter().map(|n| ask(n, &n.replace('_', ""), t0)).collect();
    pending.push(ask("EUR_USD", "eurusd", t0));
    pending.push(ask("EUR_USD&x=1", "bad", t0));
    let reply = reply_of(names.iter().map(|n| rest_price(n, NOW_MS, true)).collect());
    let (requested, ticks) = pass(&mut pending, &mut pace, t0, Ok(reply));
    assert_eq!(requested, Some(names.iter().map(ToString::to_string).collect::<Vec<_>>()));
    let series: Vec<&str> = ticks.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(series, ["EURUSD", "GBPUSD", "NZDUSD", "USDJPY", "AUDUSD", "eurusd"]);
    assert!(pending.is_empty(), "the badly named ask is dropped, not queried");

    // Over the per-request cap: the cap's worth go out, the rest wait for the next request.
    let many: Vec<String> = (0..MAX_PER_CALL + 5).map(|n| format!("AAA_{n:03}")).collect();
    let mut pending: Vec<Pending> = many.iter().map(|n| ask(n, n, t0)).collect();
    let mut pace = Pace::new(t0);
    let (first, _) = pass(&mut pending, &mut pace, t0, Ok(reply_of(vec![])));
    assert_eq!(first.as_ref().map(Vec::len), Some(MAX_PER_CALL));
    assert_eq!(pending.len(), 5);
    let (second, _) = pass(&mut pending, &mut pace, t0, Ok(reply_of(vec![])));
    assert_eq!(second, Some(many[MAX_PER_CALL..].to_vec()));
    assert!(pending.is_empty());
}

/// **The bucket bounds the requests**: with it empty the asks wait (nothing is requested), they are
/// served once a token is back, and an ask that waited past [`WANT_TTL`] is dropped unserved, its reply with it.
#[test]
fn an_empty_bucket_holds_the_asks_until_a_token_and_drops_them_past_the_ttl() {
    let t0 = Instant::now();
    let mut pace = Pace::new(t0);
    for n in 0..BURST as usize {
        let mut one = vec![ask(&format!("P{n}"), "p", t0)];
        assert!(pass(&mut one, &mut pace, t0, Ok(reply_of(vec![]))).0.is_some());
    }
    let mut waiting = vec![ask("EUR_USD", "EURUSD", t0)];
    let (requested, _) = pass(&mut waiting, &mut pace, t0, Ok(reply_of(vec![])));
    assert_eq!(requested, None, "no token, no request");
    assert_eq!(waiting.len(), 1, "the ask waits");

    let ok = Ok(reply_of(vec![rest_price("EUR_USD", NOW_MS, true)]));
    let (requested, ticks) = pass(&mut waiting, &mut pace, t0 + REFILL, ok);
    assert!(requested.is_some() && ticks.len() == 1, "served as soon as a token is back");

    let (starved_want, answer) = want("GBP_USD", "GBPUSD");
    let mut starved = vec![Pending { since: t0, want: starved_want }];
    let mut empty = Pace::new(t0);
    for n in 0..BURST as usize {
        assert!(empty.take(&[format!("Q{n}")], t0));
    }
    let (requested, _) = pass(&mut starved, &mut empty, t0 + WANT_TTL, Ok(reply_of(vec![])));
    assert_eq!(requested, None);
    assert!(starved.is_empty(), "past the TTL the ask is dropped, not served late");
    assert!(answer.try_recv().is_err(), "and its asker stops waiting: the reply is gone");
}

/// **The age bound is judged at the reply's ARRIVAL, and it is ten seconds.** The clock is read
/// after the read returns, so a read that takes 3 s ages the price by 3 s: a price 9 s old at arrival
/// seeds, one 11 s old at arrival does not, whatever its age was when the read began.
/// MUTATION PROOF: read the clock before `fetch` and the 8 s-old price seeds after a 3 s read.
#[test]
fn the_seed_age_is_judged_at_arrival_and_is_at_most_ten_seconds() {
    assert_eq!(MAX_SEED_AGE_MS, 10_000);
    let seeded = |venue_age_ms: i64, read_ms: i64| {
        let now = std::cell::Cell::new(NOW_MS);
        let t0 = Instant::now();
        let mut pending = vec![ask("EUR_USD", "EURUSD", t0)];
        let mut ticks = Vec::new();
        serve(
            &mut pending,
            &mut Pace::new(t0),
            t0,
            || now.get(),
            |_| {
                now.set(NOW_MS + read_ms); // the read takes this long
                Ok(reply_of(vec![rest_price("EUR_USD", NOW_MS - venue_age_ms, true)]))
            },
            |_, quote| ticks.push(quote),
        );
        ticks
    };
    let nine = seeded(9_000, 0);
    assert_eq!(nine.len(), 1, "9 s old at arrival seeds");
    assert_eq!(nine[0].local_timestamp - nine[0].timestamp, 9_000);
    assert!(seeded(11_000, 0).is_empty(), "11 s old at arrival does not");
    assert_eq!(seeded(8_000, 0).len(), 1, "8 s old and a quick read seeds");
    assert!(
        seeded(8_000, 3_000).is_empty(),
        "8 s old when the read began is 11 s old when it ended"
    );
    assert_eq!(seeded(6_000, 3_000).len(), 1, "6 s + a 3 s read is 9 s at arrival: seeds");
    let arrived = seeded(6_000, 3_000);
    assert_eq!(arrived[0].local_timestamp, NOW_MS + 3_000, "stamped at arrival, not at the start");
}

/// The bound of the one REST read is a GLOBAL timeout on the built agent (dial, request and reply),
/// inside the door's price wait.
#[test]
fn the_rest_read_is_bounded_to_three_seconds_globally() {
    assert_eq!(seed_agent().config().timeouts().global, Some(SEED_BOUND));
    assert_eq!(SEED_BOUND, Duration::from_secs(3));
    assert!(COLLECT < Duration::from_secs(1), "a burst's window must not eat the door's wait");
}

// --- over a loopback OANDA: the real requests, the real threads ----------------------------------------------------

/// A loopback OANDA host: REST answered by `rest` (given the request target), every pricing STREAM open accepted and
/// held UNANSWERED (no response head: the hung open of the evidence) until the test answers or releases it.
pub(super) struct Loopback {
    pub(super) base: String,
    /// The head of every request, in arrival order.
    heads: Arc<Mutex<Vec<String>>>,
    held: Arc<Mutex<Vec<TcpStream>>>,
    released: Arc<AtomicBool>,
}

pub(super) fn loopback(rest: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> Loopback {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("local addr"));
    let server =
        Loopback { base, heads: Arc::default(), held: Arc::default(), released: Arc::default() };
    let (heads, held, released) =
        (Arc::clone(&server.heads), Arc::clone(&server.held), Arc::clone(&server.released));
    let rest = Arc::new(rest);
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let (heads, held, released, rest) =
                (heads.clone(), held.clone(), released.clone(), rest.clone());
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0_u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if conn.read(&mut byte).unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let target = head.split(' ').nth(1).unwrap_or_default().to_string();
                heads.lock().unwrap().push(head);
                if target.contains("/pricing/stream") {
                    if !released.load(Ordering::Relaxed) {
                        held.lock().unwrap().push(conn);
                    }
                    return;
                }
                let (status, body) = rest(&target);
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = conn.write_all(reply.as_bytes());
            });
        }
    });
    server
}

impl Loopback {
    /// The heads of the requests whose target holds `path` and is no pricing stream open.
    fn requests(&self, path: &str) -> Vec<String> {
        self.heads
            .lock()
            .unwrap()
            .iter()
            .filter(|h| h.contains(path) && !h.contains("/pricing/stream"))
            .cloned()
            .collect()
    }

    /// The heads of the REST pricing requests (not the stream opens).
    fn pricing_requests(&self) -> Vec<String> {
        self.requests("/pricing?")
    }

    /// The heads of the stream opens.
    fn stream_opens(&self) -> Vec<String> {
        self.heads
            .lock()
            .unwrap()
            .iter()
            .filter(|h| h.contains("/pricing/stream"))
            .cloned()
            .collect()
    }

    fn streams_held(&self) -> usize {
        self.held.lock().unwrap().len()
    }

    /// Answer every held stream open with a chunked 200 carrying this one line.
    fn stream_line(&self, line: &str) {
        let head = "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\n\
                    transfer-encoding: chunked\r\n\r\n";
        let chunk = format!("{:x}\r\n{line}\n\r\n", line.len() + 1);
        for stream in self.held.lock().unwrap().iter_mut() {
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(chunk.as_bytes());
            let _ = stream.flush();
        }
    }

    /// Answer every held stream open 401 and let it go.
    fn refuse_streams(&self) {
        for mut stream in self.held.lock().unwrap().drain(..) {
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            );
        }
    }

    /// Close every held open and refuse (drop) later ones: the engine's dials fail at once.
    pub(super) fn release(&self) {
        self.released.store(true, Ordering::Relaxed);
        self.held.lock().unwrap().clear();
    }
}

/// A REST host that answers the instruments the request names, each tradeable and 400 ms old.
fn echo_prices(target: &str) -> (u16, String) {
    let names = target.split("instruments=").nth(1).unwrap_or_default();
    let entries = names.split(',').map(|n| rest_price(n, now_ms() - 400, true)).collect();
    (200, reply_of(entries).to_string())
}

/// How long an asker of the seed lane waits for its answer in these tests.
const ANSWER_WAIT: Duration = Duration::from_secs(20);

/// A seed lane thread over `server`, fed by the returned line: dropping the line ends it.
fn run_lane(server: &Loopback) -> (std::sync::mpsc::Sender<Want>, std::thread::JoinHandle<()>) {
    let (line, asks) = channel();
    let config = config_on(&server.base);
    (line, std::thread::spawn(move || seed_main(asks, &config)))
}

/// **THE EVIDENCE, end to end:** a new pair is subscribed through the engine's session client; the account's pricing
/// stream open hangs with no response head (the host that answers two opens in three with nothing); the first tick
/// arrives from the REST pricing endpoint inside the bound, with the request, auth and label right, and the stream's
/// own tick, when it does come, REPLACES the seed. The subscription names the USER name `USDJPY`: the wire asked is
/// its kept row's `USD_JPY` (on the REST read and the stream open alike), and every tick is keyed `USDJPY` (decision
/// 0290).
#[test]
fn a_new_pair_is_priced_from_rest_while_the_stream_open_hangs_and_the_stream_takes_over() {
    crate::test_support::kept_list_for_tests();
    let server = loopback(echo_prices);
    let sink = Arc::new(RecordingSink::default());
    let engine = real(config_on(&server.base));
    let mut client = client_of(&engine, &sink);
    let started = Instant::now();
    client.subscribe_quotes(Symbol::new("USDJPY")).expect("subscribed");

    wait_until("the REST seed", || !sink.quotes().is_empty());
    assert!(
        started.elapsed() < SEED_BOUND + COLLECT * 2,
        "the first tick took {:?}: it must not ride the stream open",
        started.elapsed()
    );
    wait_until("the stream open to be dialled", || server.streams_held() == 1);
    let quotes = sink.quotes();
    assert_eq!(quotes.len(), 1, "exactly the seed while the stream is silent");
    let (venue, symbol, seed) = &quotes[0];
    assert_eq!((venue.as_str(), symbol.as_str()), ("oanda", "USDJPY"), "labelled like the stream");
    assert_eq!((seed.bid, seed.ask), (1.09, 1.0901));
    assert!(now_ms() - seed.timestamp < MAX_SEED_AGE_MS, "the venue's own time, and fresh");

    let requests = server.pricing_requests();
    assert_eq!(requests.len(), 1, "one read: {requests:?}");
    let head = requests[0].to_ascii_lowercase();
    assert!(head.starts_with("get /v3/accounts/acct-1/pricing?instruments=usd_jpy "), "{head}");
    assert!(head.contains("authorization: bearer tok"), "{head}");
    assert!(head.contains("accept-datetime-format: unix"), "{head}");
    let open = server.stream_opens()[0].to_ascii_lowercase();
    assert!(
        open.starts_with("get /v3/accounts/acct-1/pricing/stream?instruments=usd_jpy "),
        "{open}"
    );
    assert!(open.contains("authorization: bearer tok"), "{open}");

    // The stream finally answers: its tick is the next one.
    server.stream_line(&price_line("USD_JPY", now_ms(), "1.09500"));
    wait_until("the stream's tick", || sink.quotes().len() == 2);
    assert_eq!(sink.quotes()[1].2.bid, 1.095, "the stream's price replaces the seed");
    assert_eq!(server.pricing_requests().len(), 1, "no second REST read");

    server.release();
    client.shutdown();
}

/// **OANDA's passing 401 on a price stream** (measured on the CI box, 2026-11-06 03:28:15 and 03:28:23 on `GBPUSD`, the next
/// open served), over the engine's REAL dial, with the REST first-price read refused too. Each refusal is asked again
/// on the row's normal backoff (`the_pricing_stream_and_the_bar_poll_wait_the_market_rows_fixed_three_seconds` pins its
/// 3 s), the status does not blame the credentials, one refusal episode is one `Stale` (OANDA answered: no gap, so the
/// node's connection dead-man never counts it, decision 0336), and the stream that opens brings the price back and
/// closes it.
#[test]
fn a_401_on_a_price_stream_open_retries_on_the_backoff_and_the_price_comes_back() {
    crate::test_support::kept_list_for_tests();
    let server = loopback(|_| (401, json!({ "errorMessage": "Insufficient" }).to_string()));
    let sink = Arc::new(RecordingSink::default());
    let engine = real(config_on(&server.base));
    let mut client = client_of(&engine, &sink);
    client.subscribe_quotes(Symbol::new("GBPUSD")).expect("subscribed");

    for _ in 0..2 {
        wait_until("a stream open", || server.streams_held() == 1);
        server.refuse_streams();
    }
    wait_until("the status to say the 401", || client.status().text.contains("HTTP 401"));
    let status = client.status();
    assert!(status.text.contains("good token"), "a passing 401 does not blame the key: {status:?}");
    assert_eq!(status.state, DataClientConnectionState::Error, "{status:?}");

    wait_until("the open after the refusals", || server.streams_held() == 1);
    assert!(sink.quotes().is_empty(), "nothing is made up while it is refused");

    server.stream_line(&price_line("GBP_USD", now_ms(), "1.30000"));
    wait_until("the price to come back", || sink.quotes().len() == 1);
    assert_eq!(sink.quotes()[0].1, "GBPUSD");
    assert_eq!(sink.quotes()[0].2.bid, 1.3);

    assert_matches!(
        statuses(&sink, "GBPUSD", "quotes").as_slice(),
        [StreamStatus::Stale { .. }, StreamStatus::Live { gap_started_timestamp_ms: Some(_) }],
        "two refusals are one episode, never a gap, closed by the stream's first price"
    );
    // The driver says a session is live on its first confirmed frame, just after that frame's quote reached the sink.
    wait_until("the session to say it is live", || {
        client.status().state == DataClientConnectionState::Connected
    });
    assert!(client.status().text.starts_with("LIVE"), "{:?}", client.status());

    server.release();
    client.shutdown();
}

/// **Many new pairs at once go out as ONE request** through the real lane thread: five asks queued
/// together are one `instruments=` list, and every pair is answered under its own label.
#[test]
fn five_new_pairs_at_once_are_one_request_and_five_seeds() {
    let server = loopback(echo_prices);
    let (line, lane) = run_lane(&server);
    let pairs = [
        ("EUR_USD", "EURUSD"),
        ("GBP_USD", "GBPUSD"),
        ("NZD_USD", "NZDUSD"),
        ("USD_JPY", "USDJPY"),
        ("AUD_USD", "AUDUSD"),
    ];
    let answers: Vec<_> = pairs
        .iter()
        .map(|(instrument, series)| {
            let (ask, answer) = want(instrument, series);
            line.send(ask).unwrap();
            answer
        })
        .collect();
    let mut labels: Vec<String> = answers
        .iter()
        .map(|answer| answer.recv_timeout(ANSWER_WAIT).expect("a seed").symbol.as_str().to_string())
        .collect();
    let requests = server.pricing_requests();
    assert_eq!(requests.len(), 1, "one combined request, not five: {requests:?}");
    assert!(
        requests[0].contains("instruments=EUR_USD,GBP_USD,NZD_USD,USD_JPY,AUD_USD "),
        "{}",
        requests[0]
    );
    labels.sort();
    assert_eq!(labels, ["AUDUSD", "EURUSD", "GBPUSD", "NZDUSD", "USDJPY"]);
    drop(line);
    lane.join().unwrap();
}

/// **A REST error and a closed market seed nothing, and neither is retried**: one request each, no tick (the asker's
/// reply is dropped), and asking the same pair again inside the floor makes no second request.
#[test]
fn a_rest_error_or_a_closed_market_seeds_nothing_and_is_not_retried() {
    let closed = |target: &str| {
        let names = target.split("instruments=").nth(1).unwrap_or_default();
        let entries = names.split(',').map(|n| rest_price(n, now_ms(), false)).collect();
        (200, reply_of(entries).to_string())
    };
    type RestScript = Box<dyn Fn(&str) -> (u16, String) + Send + Sync>;
    let failing: [(&str, RestScript); 2] = [
        ("HTTP 500", Box::new(|_| (500, r#"{"errorMessage":"boom"}"#.to_string()))),
        ("closed market", Box::new(closed)),
    ];
    for (name, rest) in failing {
        let server = loopback(rest);
        let (line, lane) = run_lane(&server);
        let (ask, first) = want("EUR_USD", "EURUSD");
        line.send(ask).unwrap();
        assert!(first.recv_timeout(ANSWER_WAIT).is_err(), "{name}: nothing may be seeded");
        assert_eq!(server.pricing_requests().len(), 1, "{name}: the one request");
        let (ask, again) = want("EUR_USD", "EURUSD");
        line.send(ask).unwrap();
        assert!(again.recv_timeout(ANSWER_WAIT).is_err(), "{name}: dropped inside the floor");
        assert_eq!(server.pricing_requests().len(), 1, "{name}: no retry inside the floor");
        drop(line);
        lane.join().unwrap();
    }
}

/// **A REST host that never answers is given up on at the bound** and feeds nothing; the asker hears so at the
/// bound, and the lane is back at its loop (dropping its line ends it at once) rather than held behind the dead read.
#[test]
fn a_rest_host_that_never_answers_is_abandoned_at_the_bound() {
    let server = loopback(|_| {
        std::thread::sleep(SEED_BOUND * 3);
        (200, reply_of(vec![]).to_string())
    });
    let (line, lane) = run_lane(&server);
    let (ask, answer) = want("EUR_USD", "EURUSD");
    let asked = Instant::now();
    line.send(ask).unwrap();
    assert!(answer.recv_timeout(ANSWER_WAIT).is_err(), "a read that timed out feeds nothing");
    assert!(asked.elapsed() < SEED_BOUND + Duration::from_secs(2), "{:?}", asked.elapsed());
    drop(line);
    lane.join().unwrap();
    assert_eq!(server.pricing_requests().len(), 1);
}

// --- the bars poll over a loopback OANDA ---------------------------------------------------------------------------

/// One candle of `price=M`, at `ts_ms`, closing at `close`.
fn candle(ts_ms: i64, close: &str, complete: bool) -> Value {
    json!({"complete": complete, "volume": 1, "time": format!("{}.000000000", ts_ms / 1000),
           "mid": {"o": close, "h": close, "l": close, "c": close}})
}

fn candles(list: Vec<Value>) -> String {
    json!({"instrument": "EUR_USD", "granularity": "M1", "candles": list}).to_string()
}

/// A `1m` bars lane of `EURUSD` over a loopback candles host on a clock the test moves ([`bars_rig_on`]'s script).
pub(super) struct BarsRig {
    pub(super) server: Loopback,
    pub(super) clock: Arc<AtomicI64>,
    pub(super) sink: Arc<RecordingSink>,
    pub(super) client: DataClientBusClient<OandaBus>,
    engine: Arc<DataClientBusEngine<OandaBus>>,
    polls: Arc<AtomicUsize>,
}

/// The candles of [`BarsRig`]: `A` and `B` closed before [`T0`], `C` forming at it, `D` the minute after.
pub(super) const A: i64 = T0 - 120_000;
pub(super) const B: i64 = T0 - 60_000;
pub(super) const C: i64 = T0;
pub(super) const D: i64 = T0 + 60_000;

/// The candles `closed` complete, then `forming` forming, as one answer.
fn answer(closed: &[i64], forming: Option<i64>) -> (u16, String) {
    let mut list: Vec<Value> = closed.iter().map(|ts| candle(*ts, "1.2", true)).collect();
    list.extend(forming.map(|ts| candle(ts, "1.3", false)));
    (200, candles(list))
}

/// A [`BarsRig`] whose candles host answers the `n`-th seed (`count=300`) with `script(true, n)` and the `n`-th poll
/// with `script(false, n)`, counting from 0.
pub(super) fn bars_rig_on(
    script: impl Fn(bool, usize) -> (u16, String) + Send + Sync + 'static,
) -> BarsRig {
    crate::test_support::kept_list_for_tests();
    let (polls, seeds) = (Arc::new(AtomicUsize::new(0)), AtomicUsize::new(0));
    let asked = Arc::clone(&polls);
    let server = loopback(move |target| {
        assert!(
            target.starts_with("/v3/instruments/EUR_USD/candles?granularity=M1&count="),
            "{target}"
        );
        assert!(target.ends_with("&price=M"), "{target}");
        if target.contains("count=300&") {
            return script(true, seeds.fetch_add(1, Ordering::SeqCst));
        }
        script(false, asked.fetch_add(1, Ordering::SeqCst))
    });
    let config = config_on(&server.base);
    let dial = crate::feed::tick::pricing_dial(&config);
    let (engine, clock) = clocked(config, dial);
    let sink = Arc::new(RecordingSink::default());
    let mut client = client_of(&engine, &sink);
    client.subscribe_bars(Symbol::new("EURUSD"), one_minute()).expect("subscribed");
    BarsRig { server, clock, sink, client, engine, polls }
}

/// The seed answers two closes `A`, `B`; the first poll `B` closed and `C` forming; the second `failure`; every later
/// one `C` closed and `D` forming.
pub(super) fn bars_rig(failure: u16) -> BarsRig {
    bars_rig_on(move |seed, n| match (seed, n) {
        (true, _) => answer(&[A, B], None),
        (false, 0) => answer(&[B], Some(C)),
        (false, 1) => (failure, json!({ "errorMessage": "refused" }).to_string()),
        (false, _) => answer(&[B, C], Some(D)),
    })
}

impl BarsRig {
    /// The seed and the first poll have landed: the seed's closes, the first poll's forming bar.
    pub(super) fn first_poll(&self) {
        wait_until("the seed", || !self.sink.seeded_bars().is_empty());
        wait_until("the first forming bar", || !self.sink.forming_bars().is_empty());
    }

    /// The poll a cadence (5 s for `1m`) later fails, and its gap is said.
    pub(super) fn failed_poll(&self) {
        advance(&self.clock, 5_000);
        wait_until("the failed poll's word", || !statuses(&self.sink, "EURUSD", "1m").is_empty());
    }

    /// The poll after the session's backoff answers: its close, then `Live`.
    pub(super) fn recovered(&self) {
        wait_until("the recovery", || statuses(&self.sink, "EURUSD", "1m").len() == 2);
    }

    /// The closes the lane wrote (the seed's are apart).
    fn closes(&self) -> Vec<i64> {
        self.sink.closed_bars().into_iter().map(|(.., bar)| bar.timestamp).collect()
    }
}

/// **bars: the REST seed, then the closes, then `Live`** (the bar-lane `StreamStatus` contract), each failure in its
/// word. The 300-bar seed is the lane's warm-up and holds only complete candles; the first poll re-emits no seeded close
/// and hands the forming bar; a failed poll says `GapStart` (a 5xx) or `Stale` (a 4xx OANDA answered); the poll after
/// the session's backoff is sized from the series' last close, emits the caught-up close FIRST and `Live` after it, so
/// the lossless lane is repaired when consumers see the recovery.
#[test]
fn a_bars_lane_seeds_then_closes_then_says_live_and_a_failed_poll_says_its_word() {
    for (failure, gap) in [(502, "GapStart"), (400, "Stale")] {
        let rig = bars_rig(failure);
        rig.first_poll();
        let seeded = rig.sink.seeded_bars();
        let seed: Vec<i64> = seeded[0].3.iter().map(|b| b.timestamp).collect();
        assert_eq!((seeded.len(), seed), (1, vec![A, B]), "{failure}: the complete candles alone");
        assert!(rig.closes().is_empty(), "{failure}: the first poll re-emits no seeded close");
        assert_eq!(rig.sink.forming_bars()[0].3.timestamp, C);

        rig.failed_poll();
        let said = statuses(&rig.sink, "EURUSD", "1m");
        assert!(format!("{:?}", said[0]).starts_with(gap), "{failure}: {said:?}");

        rig.recovered();
        assert_eq!(rig.closes(), [C], "{failure}: the caught-up close, once");
        assert_eq!(rig.wrote(), ["close 0", "live"], "{failure}: no close was missed, so no fill");
        assert_matches!(
            statuses(&rig.sink, "EURUSD", "1m")[1],
            StreamStatus::Live { gap_started_timestamp_ms: Some(_) }
        );
        let calls = rig.sink.recorded();
        let close_at = calls.iter().position(|c| matches!(c, SinkCall::CloseBar { .. }));
        let live_at = calls.iter().position(|c| {
            matches!(c, SinkCall::StreamStatus { status: StreamStatus::Live { .. }, .. })
        });
        assert!(close_at < live_at, "{failure}: the close before the Live");
        wait_until("the forming bar after", || {
            rig.sink.forming_bars().iter().any(|(.., bar)| bar.timestamp == D)
        });
        // The seed asks 300; every poll asks three: the first from the seed's newest close `B` (a minute before `T0`),
        // the others from the cursor, still `B`, at `T0 + 5 s`.
        let (seeds, polls) = rig.counts();
        assert_eq!(seeds, 1, "{failure}: one seed");
        assert_eq!(polls, ["3", "3", "3"], "{failure}");
        assert_eq!(rig.polls.load(Ordering::SeqCst), 3);
    }
}

impl BarsRig {
    /// How many seeds the host was asked, and each poll's `count`, in order.
    fn counts(&self) -> (usize, Vec<String>) {
        let counts: Vec<String> = self
            .server
            .requests("/candles?")
            .iter()
            .filter_map(|h| h.split("count=").nth(1)?.split('&').next().map(str::to_string))
            .collect();
        let (seeds, polls): (Vec<String>, Vec<String>) =
            counts.into_iter().partition(|c| c == "300");
        (seeds.len(), polls)
    }
}

/// **A bar that closes between the seed's read and the first poll's is emitted exactly once**: the first poll waits for
/// the seed, asks a tail that reaches back to the seed's newest close `B`, and emits every close past it (`C`, which the
/// seed did not hold) and none the seed held; the next poll emits it no second time.
#[test]
fn a_bar_closed_between_the_seed_and_the_first_poll_is_emitted_once() {
    let rig =
        bars_rig_on(|seed, _| if seed { answer(&[A, B], None) } else { answer(&[B, C], Some(D)) });
    wait_until("the seed", || !rig.sink.seeded_bars().is_empty());
    wait_until("the first poll's close", || !rig.closes().is_empty());
    let seed: Vec<i64> = rig.sink.seeded_bars()[0].3.iter().map(|b| b.timestamp).collect();
    assert_eq!(seed, [A, B]);
    assert_eq!(rig.closes(), [C], "the bar the seed missed, once");
    advance(&rig.clock, 5_000);
    wait_until("the second poll", || rig.sink.forming_bars().len() == 2);
    assert_eq!(rig.closes(), [C], "no close twice");
    // From the seed's `B` at `T0`: three; from the cursor's `C` at `T0 + 5 s`: two.
    assert_eq!(rig.counts(), (1, vec!["3".to_string(), "2".to_string()]));
}

/// **A later holder's seed ends where the stream stood, so a bar closed since is heard once**: a second lane joins the
/// running stream (its cursor at `B`) while `C` has closed, and its seed's read holds `C`; the seed ends at `B`, and `C`
/// reaches it from the stream's next poll, once, as it reaches the first lane.
#[test]
fn a_later_holders_seed_ends_where_the_stream_stood_and_hears_a_newer_close_once() {
    let rig = bars_rig_on(|seed, n| match (seed, n) {
        (true, 0) => answer(&[A, B], None),
        (true, _) => answer(&[A, B, C], None),
        (false, 0) => answer(&[B], Some(C)),
        (false, _) => answer(&[B, C], Some(D)),
    });
    rig.first_poll();
    let later = Arc::new(RecordingSink::default());
    let mut joined = client_of(&rig.engine, &later);
    joined.subscribe_bars(Symbol::new("EURUSD"), one_minute()).expect("joined");
    wait_until("the later seed", || !later.seeded_bars().is_empty());
    let seed: Vec<i64> = later.seeded_bars()[0].3.iter().map(|b| b.timestamp).collect();
    assert_eq!(seed, [A, B], "the later seed ends at the stream's cursor");
    advance(&rig.clock, 5_000);
    let closes = |sink: &RecordingSink| -> Vec<i64> {
        sink.closed_bars().into_iter().map(|(.., bar)| bar.timestamp).collect()
    };
    wait_until("the close on both lanes", || closes(&later) == [C] && rig.closes() == [C]);
    assert_eq!(rig.counts().0, 2, "two seeds");
    joined.shutdown();
}

// --- the closes a failed poll missed: ONE fill ahead of the live close (decision 0344) ---------------------------

/// The minutes after [`D`].
const E: i64 = T0 + 120_000;
const F: i64 = T0 + 180_000;

impl BarsRig {
    /// What the lane wrote of closed bars and of its recovery, in order, each bar as its minute from [`T0`]: a
    /// `fill [..]`, a `close n`, the recovery's `live`.
    fn wrote(&self) -> Vec<String> {
        let minute = |bar: &Bar| (bar.timestamp - T0) / 60_000;
        self.sink
            .recorded()
            .iter()
            .filter_map(|call| match call {
                SinkCall::FillBars { bars, .. } => {
                    Some(format!("fill {:?}", bars.iter().map(minute).collect::<Vec<_>>()))
                }
                SinkCall::CloseBar { bar, .. } => Some(format!("close {}", minute(bar))),
                SinkCall::StreamStatus { status: StreamStatus::Live { .. }, .. } => {
                    Some("live".to_string())
                }
                _ => None,
            })
            .collect()
    }
}

/// A [`BarsRig`] past an outage, returned once its recovery's `Live` is said. The seed answers `A`, `B` and the first
/// poll `B` closed with `C` forming (the cursor stands at `B`). Then the clock passes every period of `new`, the poll
/// asked then and the `failures - 1` after it fail (a 502 each), and the first answered poll holds `new` closed past
/// the cursor with the minute after forming; every later poll holds that minute closed too.
fn recovered_after(failures: usize, new: &'static [i64]) -> BarsRig {
    let next = new.last().expect("a close past the cursor") + 60_000;
    let rig = bars_rig_on(move |seed, n| {
        let closed = [&[B][..], new].concat();
        match (seed, n) {
            (true, _) => answer(&[A, B], None),
            (false, 0) => answer(&[B], Some(C)),
            (false, n) if n <= failures => (502, json!({ "errorMessage": "down" }).to_string()),
            (false, n) if n == failures + 1 => answer(&closed, Some(next)),
            (false, _) => answer(&[&closed[..], &[next][..]].concat(), Some(next + 60_000)),
        }
    });
    rig.first_poll();
    advance(&rig.clock, 60_000 * new.len() as i64 + 5_000);
    wait_until("the failed poll's word", || !statuses(&rig.sink, "EURUSD", "1m").is_empty());
    rig.recovered();
    rig
}

/// **One period missed is a fill of one, and the period that ended last is the live close** (the near side of the
/// boundary is `a_bars_lane_seeds_then_closes_then_says_live_and_a_failed_poll_says_its_word`: one close past the
/// cursor is the live close alone). Two closes past the cursor at the first answered poll after a failed one: the
/// older is a close the outage hid, handed as ONE fill the core folds late; the newest is the close a healthy poll
/// would be handing now, and follows it as a close. The `Live` comes after both.
#[test]
fn a_failed_poll_that_missed_one_period_hands_it_as_a_fill_ahead_of_the_live_close() {
    let rig = recovered_after(1, &[C, D]);
    assert_eq!(rig.wrote(), ["fill [0]", "close 1", "live"]);
}

/// **Three missed closes, then a live one** (MOM-6's test for this venue): the three are ONE fill, oldest first, the
/// fourth the live close after it; and the poll after that hands its close as a close, as every poll did before.
#[test]
fn three_missed_closes_are_one_fill_then_the_live_close_and_the_next_poll_closes_as_ever() {
    let rig = recovered_after(1, &[C, D, E, F]);
    assert_eq!(rig.wrote(), ["fill [0, 1, 2]", "close 3", "live"]);
    advance(&rig.clock, 60_000);
    wait_until("the next poll's close", || rig.closes().len() == 2);
    assert_eq!(rig.wrote(), ["fill [0, 1, 2]", "close 3", "live", "close 4"], "no second fill");
}

/// **A failed poll followed by another failed poll**: neither hands anything, and the first poll that answers hands
/// what both missed as ONE fill, then the live close.
#[test]
fn two_failed_polls_in_a_row_hand_what_they_missed_as_one_fill_at_the_first_answer() {
    let rig = recovered_after(2, &[C, D, E]);
    assert_eq!(rig.wrote(), ["fill [0, 1]", "close 2", "live"]);
    assert_eq!(rig.polls.load(Ordering::SeqCst), 4, "the first poll, two failed, the answered one");
}

/// The one-minute bars the bar-lane tests here ask for.
pub(super) fn one_minute() -> BarInterval {
    BarInterval::from_word("1m").expect("an interval")
}
