//! A session lane's health words: a top-of-book lane says its stream's gaps on `quotes` and as the quote tape's hole
//! (`tape-hole`, the one word the recorder stores a quote hole under), a bars lane on its interval, a trades lane on
//! `trades` (its venue's voice gives it one, polymarket's), and a lane with no book on any other stream says none.
//! Then the one emission (`emit`): what each decoded event writes to the sink, and when it wakes.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use vike_data::{DataClientSink, RecordingSink, SinkCall};
use vike_marketdata::{FundingRate, L2Book, L2BookLevel, Symbol};
use vike_model::{InstrumentKey, StreamStatus, Venue};

use super::*;
use crate::data_client::context::DataClientContext;
use crate::klines::kline_to_bar;

/// A lane of `A` with no book, writing `sink`.
fn lane(sink: &Arc<RecordingSink>) -> Arc<DataClientBusLane> {
    lane_of(sink, "A")
}

/// A lane of `symbol` with no book, writing `sink`.
fn lane_of(sink: &Arc<RecordingSink>, symbol: &str) -> Arc<DataClientBusLane> {
    Arc::new_cyclic(|me| DataClientBusLane {
        me: me.clone(),
        sink: Arc::clone(sink) as Arc<dyn DataClientSink>,
        wake: Arc::new(|| {}),
        venue: "binance",
        instrument: InstrumentKey { venue: Venue::Binance, symbol: Symbol::new(symbol) },
        series: None,
        book: LaneBook::None,
        status: None,
        warm: Mutex::new(Warm::default()),
        gone: AtomicBool::new(false),
        bar_close_tick: true,
        fill: None,
        last_close: AtomicI64::new(i64::MIN),
        fill_close: AtomicI64::new(i64::MIN),
    })
}

#[test]
fn a_top_lane_says_its_gap_on_quotes_and_as_a_tape_hole_a_trades_lane_on_trades_and_a_mark_lane_none()
 {
    let sink = Arc::new(RecordingSink::default());
    let a = Symbol::new("A");
    let gap = StreamStatus::GapStart { at_timestamp_ms: 5 };
    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(5) };
    let top = lane(&sink);
    for status in [gap, live] {
        top.event(&DataClientBusStream::Top(a), DataClientBusHolderEvent::Health(status));
    }
    lane(&sink).event(&DataClientBusStream::Trades(a), DataClientBusHolderEvent::Health(gap));
    lane(&sink).event(&DataClientBusStream::Mark(a), DataClientBusHolderEvent::Health(gap));
    let mut said: Vec<(String, String, String, StreamStatus)> = [gap, live]
        .into_iter()
        .flat_map(|s| ["quotes", "tape-hole"].map(|word| (word, s)))
        .map(|(word, s)| ("binance".to_string(), "A".to_string(), word.to_string(), s))
        .collect();
    said.push(("binance".to_string(), "A".to_string(), "trades".to_string(), gap));
    assert_eq!(sink.stream_statuses(), said);
}

/// **A bars lane says its stream's health on its interval** (oanda's poll, ig's candles: a venue whose voice gives a
/// bars stream one), and nothing else.
#[test]
fn a_bars_lane_says_its_health_on_its_interval() {
    let sink = Arc::new(RecordingSink::default());
    let minute = BarInterval::from_word("1m").expect("1m");
    let bars = DataClientBusStream::Bars(Symbol::new("A"), minute);
    let gap = StreamStatus::GapStart { at_timestamp_ms: 5 };
    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(5) };
    let lane = lane(&sink);
    for status in [gap, live] {
        lane.event(&bars, DataClientBusHolderEvent::Health(status));
    }
    let said = sink.stream_statuses();
    let word = |s| ("binance".to_string(), "A".to_string(), "1m".to_string(), s);
    assert_eq!(said, [word(gap), word(live)]);
}

/// **A TOP lane's outage is ONE quote-tape hole, and a clean run none** (decision 0193: the recorder stores a quote
/// hole only under `tape-hole`). The engine tells a top-of-book stream's holders `GapStart` once when its connection
/// drops and `Live` once before its first quote after (`crate::data_client::bus::engine`'s
/// `a_top_drop_opens_and_closes_its_gap_and_leaves_the_pumps_link_alone`): a lane told that outage, as the engine
/// tells it, opens the hole once and closes it once; a lane whose connection never dropped says no hole.
#[test]
fn a_top_lanes_outage_is_one_tape_hole_and_a_clean_run_none() {
    let sink = Arc::new(RecordingSink::default());
    let quote = DataClientEvent::Quote(vike_marketdata::TickQuote {
        timestamp: 1,
        local_timestamp: 0,
        bid: 1.0,
        ask: 1.1,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Symbol::default(),
    });
    let gap = StreamStatus::GapStart { at_timestamp_ms: 5 };
    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(5) };
    let outage = [
        DataClientBusHolderEvent::Open,
        DataClientBusHolderEvent::Live,
        DataClientBusHolderEvent::Data(&quote, 0),
        DataClientBusHolderEvent::Down("the socket dropped"),
        DataClientBusHolderEvent::Health(gap),
        DataClientBusHolderEvent::Open,
        DataClientBusHolderEvent::Live,
        DataClientBusHolderEvent::Health(live),
        DataClientBusHolderEvent::Data(&quote, 0),
    ];
    let a = lane_of(&sink, "A");
    for event in outage {
        a.event(&DataClientBusStream::Top(Symbol::new("A")), event);
    }
    let b = lane_of(&sink, "B");
    for event in [
        DataClientBusHolderEvent::Open,
        DataClientBusHolderEvent::Live,
        DataClientBusHolderEvent::Data(&quote, 0),
        DataClientBusHolderEvent::Data(&quote, 0),
    ] {
        b.event(&DataClientBusStream::Top(Symbol::new("B")), event);
    }
    let holes = |symbol: &str| -> Vec<StreamStatus> {
        let said = sink.stream_statuses().into_iter();
        said.filter(|(_, s, word, _)| s == symbol && word == "tape-hole")
            .map(|(.., st)| st)
            .collect()
    };
    assert_eq!(holes("A"), [gap, live], "one open and one close of the outage's hole");
    assert!(holes("B").is_empty(), "a clean run says no hole");
}

// --- the one emission ----------------------------------------------------------------------------

fn emitting(sink: &Arc<RecordingSink>, wakes: &Arc<AtomicUsize>) -> DataClientContext {
    let wakes = Arc::clone(wakes);
    DataClientContext {
        venue: "binance",
        sink: sink.clone(),
        status: Arc::default(),
        wake: Arc::new(move || {
            wakes.fetch_add(1, Ordering::SeqCst);
        }),
        stop: Arc::default(),
        own: (),
    }
}

/// The lane key [`emit`] takes: `symbol` on binance, the venue [`emitting`]'s context names.
fn at(symbol: &str) -> InstrumentKey {
    InstrumentKey::new(Venue::Binance, symbol)
}

/// A bars lane's series [`emit`] takes: `symbol`'s `1m` on binance.
fn bars_of(symbol: &str) -> Option<SeriesKey> {
    Some(SeriesKey { instrument: at(symbol), interval: interval("1m") })
}

/// The interval `word` names.
fn interval(word: &str) -> BarInterval {
    BarInterval::from_word(word).expect("a bar interval")
}

fn bar(ts: i64, close: f64) -> Bar {
    kline_to_bar(ts, close, close, close, close, 1.0)
}

fn quote(ts: i64) -> TickQuote {
    TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid: 1.0,
        ask: 2.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Default::default(),
    }
}

/// The one emission, with a lane's context.
fn emit(
    ctx: &DataClientContext,
    instrument: InstrumentKey,
    series: Option<SeriesKey>,
    event: DataClientEvent,
) {
    super::emit(&*ctx.sink, &*ctx.wake, ctx.venue, instrument, series, event);
}

fn trade_at(price: f64, size: f64) -> TickTrade {
    TickTrade {
        timestamp: 7,
        local_timestamp: 0,
        price,
        size,
        is_buyer_maker: false,
        symbol: Default::default(),
    }
}

/// A quote carries its receive time, and a quote with no venue time takes it as its `ts` (B-21, the
/// A1 rule); one with a venue time keeps it.
#[test]
fn a_quote_with_no_venue_time_takes_its_receive_time() {
    let (sink, wakes) = (Arc::new(RecordingSink::default()), Arc::new(AtomicUsize::new(0)));
    let ctx = emitting(&sink, &wakes);
    emit(&ctx, at("BTCUSDT"), None, DataClientEvent::Quote(quote(0)));
    emit(&ctx, at("BTCUSDT"), None, DataClientEvent::Quote(quote(5)));
    let quotes = sink.quotes();
    let (timeless, timed) = (&quotes[0].2, &quotes[1].2);
    assert!(
        timeless.local_timestamp > 0 && timeless.timestamp == timeless.local_timestamp,
        "{timeless:?}"
    );
    assert!(timed.local_timestamp > 0 && timed.timestamp == 5, "{timed:?}");
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
}

/// A print the one trade guard refuses never reaches the sink (and wakes nothing); a good one carries
/// its receive time.
#[test]
fn a_print_the_guard_refuses_never_reaches_the_sink() {
    let (sink, wakes) = (Arc::new(RecordingSink::default()), Arc::new(AtomicUsize::new(0)));
    let ctx = emitting(&sink, &wakes);
    emit(&ctx, at("BTCUSDT"), None, DataClientEvent::Trade(trade_at(0.0, 1.0)));
    assert!(sink.trades().is_empty());
    assert_eq!(wakes.load(Ordering::SeqCst), 0);
    let frame = vec![trade_at(10.0, 1.0), trade_at(f64::NAN, 1.0), trade_at(11.0, -1.0)];
    emit(&ctx, at("BTCUSDT"), None, DataClientEvent::Trades(frame));
    let trades = sink.trades();
    assert_eq!(trades.len(), 1, "{trades:?}");
    assert!(trades[0].2.price == 10.0 && trades[0].2.local_timestamp > 0, "{trades:?}");
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake per frame");
}

/// A mark lands on the mark verb and its funding on the funding verb (which wakes nothing alone);
/// the book's own vocabulary reaches nothing.
#[test]
fn a_mark_and_its_funding_reach_their_verbs_and_the_book_words_reach_nothing() {
    let (sink, wakes) = (Arc::new(RecordingSink::default()), Arc::new(AtomicUsize::new(0)));
    let ctx = emitting(&sink, &wakes);
    let funding = FundingRate {
        timestamp: 1,
        symbol: "BTCUSDT.P".into(),
        rate: 0.0001,
        interval_ms: None,
        next_timestamp: Some(2),
        predicted: None,
        price: None,
    };
    emit(&ctx, at("BTCUSDT.P"), None, DataClientEvent::Mark(DataClientMark { px: 100.0, ts: 1 }));
    emit(&ctx, at("BTCUSDT.P"), None, DataClientEvent::Funding(funding.clone()));
    for word in [
        DataClientEvent::BookUpdated { timestamp_ms: 1 },
        DataClientEvent::Resync,
        DataClientEvent::Ignored,
    ] {
        emit(&ctx, at("BTCUSDT.P"), None, word);
    }
    let calls = sink.recorded();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        matches!(&calls[0], SinkCall::MarkTick { price: px, timestamp: 1, .. } if *px == 100.0),
        "{calls:?}"
    );
    assert_eq!(sink.fundings(), [("binance".to_string(), "BTCUSDT.P".to_string(), funding)]);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "the mark wakes; funding and the book words do not"
    );
}

/// K1: an inferred close lands on the lossless lane ALONE (no bar-close tick, no wake); the successor's
/// forming bar, from the same frame, ticks the cache and wakes once.
#[test]
fn an_inferred_close_lands_alone_and_its_successor_ticks_and_wakes() {
    let (sink, wakes) = (Arc::new(RecordingSink::default()), Arc::new(AtomicUsize::new(0)));
    let ctx = emitting(&sink, &wakes);
    emit(&ctx, at("BTC"), bars_of("BTC"), DataClientEvent::InferredClose(bar(60, 5.0)));
    assert_eq!(sink.calls(), ["close_bar(binance,BTC,1m,5)"]);
    assert_eq!(wakes.load(Ordering::SeqCst), 0, "the close rides its successor's push");
    emit(
        &ctx,
        at("BTC"),
        bars_of("BTC"),
        DataClientEvent::Bar(BarKline { bar: bar(120, 6.0), closed: false }),
    );
    assert_eq!(
        sink.calls(),
        [
            "close_bar(binance,BTC,1m,5)",
            "bar_close_tick(binance,BTC,6,120)",
            "forming_bar(binance,BTC,1m,6)"
        ]
    );
    assert_eq!(sink.closed_bars()[0].3, bar(60, 5.0), "the bar verbatim");
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}

/// K3: a self-folded book lands whole on the lossless `book` lane, and wakes. Two book events are equal
/// when they hand over the same `Arc`.
#[test]
fn a_folded_book_lands_whole_on_the_book_lane() {
    let (sink, wakes) = (Arc::new(RecordingSink::default()), Arc::new(AtomicUsize::new(0)));
    let ctx = emitting(&sink, &wakes);
    let mut folded = L2Book::new(0.5);
    folded.apply_snapshot(7, &[L2BookLevel::new(9.5, 1.0)], &[L2BookLevel::new(10.0, 2.0)]);
    let book = Arc::new(folded);
    emit(&ctx, at("BTC"), None, DataClientEvent::Book(DataClientBook(Arc::clone(&book))));
    assert_eq!(sink.calls(), ["book:binance:BTC:Some(9.75)"]);
    assert_eq!(sink.books()[0].2.last_sequence, 7);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert_eq!(DataClientBook(Arc::clone(&book)), DataClientBook(Arc::clone(&book)));
    assert_ne!(DataClientBook(book), DataClientBook(Arc::new(L2Book::new(0.5))));
}

/// K2: a full-depth snapshot lands on the DOM's `l2_snapshot` verbatim (grid, levels, the venue's
/// time; no receive-time stamp), and wakes.
#[test]
fn a_full_depth_snapshot_lands_verbatim_on_the_dom_lane() {
    let (sink, wakes) = (Arc::new(RecordingSink::default()), Arc::new(AtomicUsize::new(0)));
    let ctx = emitting(&sink, &wakes);
    let bids = vec![L2BookLevel::new(9.5, 1.0), L2BookLevel::new(9.0, 2.0)];
    let asks = vec![L2BookLevel::new(10.0, 3.0)];
    let snapshot = DataClientEvent::DepthSnapshot {
        tick_size: 0.5,
        bids: bids.clone(),
        asks: asks.clone(),
        ts: 1_700_000_000_000,
    };
    emit(&ctx, at("BTC"), None, snapshot);
    assert_eq!(
        sink.l2_snapshots(),
        [("binance".to_string(), "BTC".to_string(), 0.5, bids, asks, 1_700_000_000_000)]
    );
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
}
