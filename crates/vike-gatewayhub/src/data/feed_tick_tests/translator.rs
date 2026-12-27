//! The translator: what a pump message becomes on a session's sink.

use super::*;

// ---- Translator --------------------------------------------------------------------------------------

fn quote_message(symbol: &str, x: f64) -> Ingest {
    Ingest::Quote(QuoteUpdate {
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        quote: quote_tick(symbol, x),
        lane: vike_execution::TickLaneNo::NONE,
    })
}

fn status_message(status: FeedStatus) -> Ingest {
    Ingest::StreamStatus(Box::new(StreamStatusUpdate {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        stream: StreamWord::TickLink,
        status,
    }))
}

fn book_message(b: L2Book) -> Ingest {
    Ingest::Book(Box::new(vike_execution::BookUpdate {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        book: Arc::new(b),
        lane: vike_execution::TickLaneNo::NONE,
    }))
}

/// Every frame is stamped with the symbol the SUBSCRIPTION named, whatever the pump labelled the tick
/// with, and the tick itself goes through untouched.
#[test]
fn quotes_and_trades_pass_through_under_the_subscribed_symbol() {
    let sink = RecordingSink::default();
    let mut tr = FeedTickTranslator::new(InstrumentKey::new(Venue::Aster, "BTCUSDT.P"));
    tr.deliver(&sink, &quote_message("btcusdt", 60_000.0), t0());
    tr.deliver(
        &sink,
        &Ingest::Trade(TradeUpdate {
            venue: vike_model::Venue::Aster,
            symbol: "btcusdt".into(),
            trade: trade_tick("btcusdt", 60_000.5),
            lane: vike_execution::TickLaneNo::NONE,
        }),
        t0(),
    );
    let calls = sink.recorded();
    assert_eq!(calls.len(), 2, "{calls:?}");
    match &calls[0] {
        SinkCall::Quote { venue, symbol, quote } => {
            assert_eq!((venue.as_str(), symbol.as_str()), ("aster", "BTCUSDT.P"));
            assert_eq!(*quote, quote_tick("btcusdt", 60_000.0), "the tick is the pump's");
        }
        other => panic!("{other:?}"),
    }
    match &calls[1] {
        SinkCall::Trade { symbol, trade, .. } => {
            assert_eq!(symbol, "BTCUSDT.P");
            assert_eq!(trade.price, 60_000.5);
        }
        other => panic!("{other:?}"),
    }
}

/// The link words: a `Disconnected` opens a gap now, the `Live` after it echoes that stamp, both ride the
/// `"ticks"` word, and a `Disconnected` makes the next book an anchor again.
#[test]
fn the_pumps_link_words_cross_as_stream_status_on_the_ticks_word() {
    let sink = RecordingSink::default();
    let mut tr = FeedTickTranslator::new(InstrumentKey::new(Venue::Binance, "BTCUSDT"));
    tr.deliver(&sink, &book_message(book(0.5, 1, &[(100.0, 1.0)], &[(100.5, 1.0)])), t0());
    tr.deliver(&sink, &status_message(FeedStatus::Disconnected), t0());
    tr.deliver(&sink, &status_message(FeedStatus::Live), t0());
    // The very same standing book after the outage: an anchor, not "nothing changed".
    tr.deliver(&sink, &book_message(book(0.5, 1, &[(100.0, 1.0)], &[(100.5, 1.0)])), t0());
    let calls = sink.recorded();
    assert_eq!(calls.len(), 4, "{calls:?}");
    let SinkCall::StreamStatus {
        stream,
        status: StreamStatus::GapStart { at_timestamp_ms: at_ts_ms },
        ..
    } = &calls[1]
    else {
        panic!("{:?}", calls[1])
    };
    assert_eq!(stream, "ticks");
    let SinkCall::StreamStatus {
        status: StreamStatus::Live { gap_started_timestamp_ms: gap_started_ts_ms },
        ..
    } = &calls[2]
    else {
        panic!("{:?}", calls[2])
    };
    assert_eq!(*gap_started_ts_ms, Some(*at_ts_ms), "the Live echoes the gap it closes");
    let SinkCall::BookUpdate { update, .. } = &calls[3] else { panic!("{:?}", calls[3]) };
    assert_eq!(update.kind, L2BookUpdateKind::Snapshot);
    // The map is the inverse of `StreamStatus::feed_status`: what the tradehub's dead-man hears.
    for (feed, wire) in [
        (FeedStatus::Disconnected, StreamStatus::GapStart { at_timestamp_ms: 1 }),
        (FeedStatus::Live, StreamStatus::Live { gap_started_timestamp_ms: None }),
        (FeedStatus::Stale, StreamStatus::Stale { newest_data_timestamp_ms: 1, now_ms: 2 }),
    ] {
        assert_eq!(wire.feed_status(), feed);
        assert_eq!(stream_status_of(feed, &mut None, 5).feed_status(), feed);
    }
}

#[test]
fn a_delay_label_crosses_and_a_message_a_pump_does_not_send_is_dropped() {
    let sink = RecordingSink::default();
    let mut tr = FeedTickTranslator::new(InstrumentKey::new(Venue::Binance, "BTCUSDT"));
    tr.deliver(
        &sink,
        &Ingest::DataDelay(Box::new(DataDelayUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            stream: StreamWord::Lane(vike_model::StreamLabel::Quotes),
            delay: StreamDelay::Delayed { lag_ms: Some(900) },
        })),
        t0(),
    );
    tr.deliver(
        &sink,
        &Ingest::Flow(Box::new(FlowUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            flow: FlowToxicity { bid: 0.1, ask: 0.2, timestamp: 1 },
        })),
        t0(),
    );
    tr.deliver(&sink, &Ingest::Watchdog, t0());
    let calls = sink.recorded();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(matches!(&calls[0], SinkCall::DataDelay { stream, .. } if stream == "quotes"));
}
