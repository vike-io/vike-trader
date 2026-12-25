//! A feed's replay of trades the recorder already took adds no row (`writer.rs`'s `TradeReplayFilter`), in one
//! process and across a restart, while equal fills of one millisecond each stay a row.

use super::*;
use vike_model::SeriesOrigin;
use vike_model::Venue;

/// What a print is here: its time and price (the helper's size and side are fixed).
fn prints(store: &HistoryStoreDataFusion) -> Vec<(i64, f64)> {
    let rows = store
        .scan_trades(SeriesOrigin::venue(Venue::Binance), "BTCUSDT.P", TimestampRange::all())
        .unwrap();
    rows.iter().map(|t| (t.timestamp, t.price)).collect()
}

/// One recorder process: spawn, send `trades`, stop.
fn record(store: &Arc<HistoryStoreDataFusion>, trades: &[TickTrade]) {
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    for t in trades {
        sink.trade(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), t.clone());
    }
    handle.shutdown();
}

#[test]
fn a_feed_restart_in_one_process_stores_each_trade_once() {
    let (_dir, store) = open_store();
    let (a, b, c) = (trade(1_000, 5.0), trade(1_001, 5.1), trade(1_002, 5.2));
    // Two equal fills at 1 001 are two rows; then the feed restarts, sends its recent trades again
    // and goes on with 1 003.
    let live = [a.clone(), b.clone(), b.clone(), c.clone()];
    let warm_up = [a, b.clone(), b, c, trade(1_003, 5.3)];
    record(&store, &[&live[..], &warm_up[..]].concat());
    assert_eq!(
        prints(&store),
        [(1_000, 5.0), (1_001, 5.1), (1_001, 5.1), (1_002, 5.2), (1_003, 5.3)]
    );
}

#[test]
fn a_restarted_recorder_takes_its_mark_from_the_store() {
    let (_dir, store) = open_store();
    let (a, b) = (trade(1_000, 5.0), trade(1_001, 5.1));
    // The first process took ONE of the two equal fills at 1 001 before it stopped; the next one's
    // feed warms up with both, then goes on with 1 002.
    record(&store, &[a.clone(), b.clone()]);
    record(&store, &[a, b.clone(), b, trade(1_002, 5.2)]);
    assert_eq!(prints(&store), [(1_000, 5.0), (1_001, 5.1), (1_001, 5.1), (1_002, 5.2)]);
}

/// **A follower is cut IN BAND** (`RecorderSink::follow_trades`): when the cut is answered the store holds every
/// trade taken before the marker (the buffer flushed there), and the cut names the newest millisecond and how many
/// of its trades came before it. The tap is handed every trade the channel accepted after the marker, on the
/// sending thread, and the cut's copy of the replay filter takes from them exactly what the writer stored. Once
/// unfollowed, the tap is handed nothing more.
#[test]
fn a_follower_is_cut_in_band_and_its_filter_takes_what_the_writer_takes() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    let send = |t: TickTrade| sink.trade(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), t);
    // Two equal fills at 1 001 before the cut, still buffered (the default flush is 30 s away).
    for t in [trade(1_000, 5.0), trade(1_001, 5.1), trade(1_001, 5.1)] {
        send(t);
    }
    let tapped = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&tapped);
    let tap: TradeTap = Arc::new(move |t: &TickTrade| into.lock().unwrap().push(t.clone()));
    let (id, answer) = sink.follow_trades("binance", "BTCUSDT.P", tap).expect("the marker is sent");
    assert_eq!(sink.follows(), 1);
    let mut cut = answer.recv_timeout(Duration::from_secs(10)).expect("the writer answers the cut");
    assert_eq!((cut.newest, cut.at_newest), (1_001, 2));
    assert_eq!(prints(&store), [(1_000, 5.0), (1_001, 5.1), (1_001, 5.1)], "flushed at the marker");
    // After it: a third fill of 1 001, the feed replaying 1 000, and 1 002, each handed over as it is sent.
    for t in [trade(1_001, 5.1), trade(1_000, 5.0), trade(1_002, 5.2)] {
        send(t);
    }
    let handed: Vec<(i64, f64)> =
        tapped.lock().unwrap().iter().map(|t| (t.timestamp, t.price)).collect();
    assert_eq!(
        handed,
        [(1_001, 5.1), (1_000, 5.0), (1_002, 5.2)],
        "on the sending thread, at once"
    );
    let taken: Vec<(i64, f64)> = tapped
        .lock()
        .unwrap()
        .iter()
        .filter(|t| cut.filter.take(t))
        .map(|t| (t.timestamp, t.price))
        .collect();
    sink.unfollow_trades("binance", "BTCUSDT.P", id);
    assert_eq!(sink.follows(), 0);
    send(trade(1_003, 5.3));
    assert_eq!(tapped.lock().unwrap().len(), 3, "an unfollowed tap is handed nothing");
    handle.shutdown();
    assert_eq!(taken, [(1_001, 5.1), (1_002, 5.2)], "the cut's filter drops the replay");
    assert_eq!(
        prints(&store),
        [(1_000, 5.0), (1_001, 5.1), (1_001, 5.1), (1_001, 5.1), (1_002, 5.2), (1_003, 5.3)],
        "the writer stored what the follower's filter took, after the cut's rows"
    );
}

/// **A followed series is cut again IN BAND** (`RecorderSink::cut_trades`): `at_cut` runs at the marker, so the
/// follower has been handed exactly the trades sent before it and is handed every one sent after; the second cut
/// names where the series stood at its own marker, the trades the follower was handed since the first included.
#[test]
fn a_followed_series_is_cut_again_at_its_own_marker() {
    let (_dir, store) = open_store();
    let (sink, handle) = RecorderSink::spawn(store.clone(), RecorderConfig::default()).unwrap();
    let send = |t: TickTrade| sink.trade(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), t);
    send(trade(1_000, 5.0));
    let tapped = Arc::new(Mutex::new(0_usize));
    let into = Arc::clone(&tapped);
    let tap: TradeTap = Arc::new(move |_: &TickTrade| *into.lock().unwrap() += 1);
    let (id, first) = sink.follow_trades("binance", "BTCUSDT.P", tap).expect("the marker is sent");
    let first = first.recv_timeout(Duration::from_secs(10)).expect("the first cut");
    assert_eq!((first.newest, first.at_newest), (1_000, 1));
    for t in [trade(1_001, 5.1), trade(1_002, 5.2), trade(1_002, 5.3)] {
        send(t);
    }
    let seen_at_cut = Arc::new(Mutex::new(None));
    let at = Arc::clone(&seen_at_cut);
    let second = sink
        .cut_trades("binance", "BTCUSDT.P", || *at.lock().unwrap() = Some(*tapped.lock().unwrap()))
        .expect("the marker is sent");
    send(trade(1_003, 5.4));
    let second = second.recv_timeout(Duration::from_secs(10)).expect("the second cut");
    assert_eq!(
        *seen_at_cut.lock().unwrap(),
        Some(3),
        "at the marker: the three trades sent before it"
    );
    assert_eq!((second.newest, second.at_newest), (1_002, 2));
    assert_eq!(*tapped.lock().unwrap(), 4, "the follower is still handed every trade");
    assert_eq!(sink.follows(), 1, "a cut registers no follower");
    sink.unfollow_trades("binance", "BTCUSDT.P", id);
    handle.shutdown();
    assert_eq!(prints(&store).len(), 5);
}
