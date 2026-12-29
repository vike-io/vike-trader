//! `market`'s reader, driven frame by frame with no socket: what a `Gap` and a sequence break stamp
//! their markers with, and what the reader keeps per key. The behaviour over a real link is
//! `crates/vike-gatewayhub-client/tests/data/link_loss.rs` and `crates/vike-gatewayhub-client/tests/data/dataclient_contract.rs`; these hold the decisions that need the
//! reader's private state.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use vike_marketdata::test_support::bar_interval;

use vike_data::{RecordingSink, SinkCall};
use vike_marketdata::{Bar, L2BookUpdate, L2BookUpdateKind, TickQuote, TickTrade};

use super::*;
use crate::frame::read_capped;

/// An opener that is never asked to dial: these tests drive the reader frame by frame with no socket.
/// Its numbers are the gatewayhub's own, so a decision that reads one reads what production reads.
struct NoDial;

impl StreamOpener for NoDial {
    fn addr(&self) -> &str {
        "127.0.0.1:1"
    }

    fn peer(&self) -> &'static str {
        "gatewayhub"
    }

    fn limits(&self) -> crate::opener::StreamLimits {
        crate::opener::StreamLimits {
            up_frame_ceiling_bytes: 64 * 1024,
            down_frame_ceiling_bytes: 8 * 1024 * 1024,
            max_symbol_bytes: 1024,
        }
    }

    fn timings(&self) -> crate::opener::StreamTimings {
        crate::opener::StreamTimings {
            sub_reply: Duration::from_secs(10),
            stream_read_floor: Duration::from_secs(45),
            reconnect_base: Duration::from_millis(250),
            reconnect_max: Duration::from_secs(5),
        }
    }

    fn failure_text(&self, e: &std::io::Error) -> String {
        format!("gatewayhub {}: {e}", self.addr())
    }

    fn open(&self, _venue: &str, _observe: &dyn Fn(&TcpStream)) -> io::Result<StreamConnection> {
        Err(io::Error::other("this opener never dials"))
    }
}

struct Rig {
    sh: Arc<Shared>,
    sink: Arc<RecordingSink>,
    state: Reader,
}

impl Rig {
    /// A reader state over `subs` (`sid`, op, phase), delivering into a recording sink. No socket: a
    /// `send` finds no writer and fails, which `deliver` ignores.
    fn new(subs: Vec<(u64, SubscriptionOperation, Phase)>) -> Self {
        Self::with_opener(Box::new(NoDial), subs)
    }

    fn with_opener(
        opener: Box<dyn StreamOpener>,
        subs: Vec<(u64, SubscriptionOperation, Phase)>,
    ) -> Self {
        let sink = Arc::new(RecordingSink::default());
        let dyn_sink: Arc<dyn DataClientSink> = sink.clone();
        Self::over(opener, sink, dyn_sink, subs)
    }

    /// [`Rig::new`] delivering into `dyn_sink` while `sink` is what the assertions read (a test whose
    /// sink wraps the recording one).
    fn over(
        opener: Box<dyn StreamOpener>,
        sink: Arc<RecordingSink>,
        dyn_sink: Arc<dyn DataClientSink>,
        subs: Vec<(u64, SubscriptionOperation, Phase)>,
    ) -> Self {
        Self::over_venue("binance", opener, sink, dyn_sink, subs)
    }

    /// [`Rig::over`] for a session of `venue` (typed as `DataClientStream::new` types it).
    fn over_venue(
        venue: &str,
        opener: Box<dyn StreamOpener>,
        sink: Arc<RecordingSink>,
        dyn_sink: Arc<dyn DataClientSink>,
        subs: Vec<(u64, SubscriptionOperation, Phase)>,
    ) -> Self {
        Self::over_label(venue, Venue::from_word(venue), opener, sink, dyn_sink, subs)
    }

    /// [`Rig::over_venue`] for a session built under `label` with `series_venue` its bars' venue (as
    /// `DataClientStream::labelled` builds one).
    fn over_label(
        label: &str,
        series_venue: Option<Venue>,
        opener: Box<dyn StreamOpener>,
        sink: Arc<RecordingSink>,
        dyn_sink: Arc<dyn DataClientSink>,
        subs: Vec<(u64, SubscriptionOperation, Phase)>,
    ) -> Self {
        let sh = Arc::new(Shared {
            opener,
            venue: label.to_string(),
            series_venue,
            sink: dyn_sink,
            inner: Mutex::new(Inner {
                link: LinkState::Up,
                subs: subs.into_iter().map(|(sid, op, phase)| (sid, Entry { op, phase })).collect(),
                stopping: false,
                exited: false,
                parked: false,
                fresh_until: None,
                retired: Vec::new(),
                floors: HashMap::new(),
                class_support: Some(true),
            }),
            changed: Condvar::new(),
            stop: AtomicBool::new(false),
            writer: Mutex::new(None),
            connecting: Mutex::new(None),
            reader: OnceLock::new(),
            retire: AtomicBool::new(false),
            bound_keys: AtomicUsize::new(0),
            conflated: AtomicU64::new(0),
        });
        Self { sh, sink, state: Reader::default() }
    }

    fn deliver(&mut self, frame: StreamDown) -> Option<End> {
        deliver(&self.sh, &mut self.state, frame)
    }

    fn statuses(&self) -> Vec<(String, StreamStatus)> {
        self.sink
            .recorded()
            .into_iter()
            .filter_map(|c| match c {
                SinkCall::StreamStatus { stream, status, .. } => Some((stream, status)),
                _ => None,
            })
            .collect()
    }
}

fn quotes(symbol: &str) -> SubscriptionOperation {
    SubscriptionOperation::Quotes { symbol: symbol.to_string() }
}

fn quote(ts: i64) -> TickQuote {
    vike_marketdata::test_support::quote(ts, 1.0, 2.0)
}

fn trade(ts: i64) -> TickTrade {
    vike_marketdata::test_support::trade(ts, 1.5, 1.0, false)
}

fn bar(ts: i64) -> Bar {
    vike_marketdata::test_support::distinct_ohlc_bar(ts, 3.0)
}

fn delta(ts: i64, seq: u64) -> L2BookUpdate {
    L2BookUpdate {
        timestamp: ts,
        local_timestamp: 0,
        sequence: seq,
        kind: L2BookUpdateKind::Delta,
        tick_size: 0.01,
        bids: Vec::new(),
        asks: Vec::new(),
        symbol: vike_marketdata::Symbol::default(),
    }
}

/// Bind key `k` to `symbol` by acknowledging the one awaiting subscription.
fn bound(symbol: &str, k: u32) -> Rig {
    let mut rig = Rig::new(vec![(1, quotes(symbol), Phase::Awaiting)]);
    assert!(rig.deliver(StreamDown::SubscribeOk { sid: 1, k }).is_none());
    rig
}

/// **A session built under a label no venue is hands its ticks and bars on under the venue it was given**
/// (`DataClientStream::labelled`, the datahub's `hyperliquid@testnet` client: a tick is named by an `InstrumentKey`
/// and a bar by a `SeriesKey`, and no label names one; the sink it is handed adds the network).
#[test]
fn a_labelled_session_hands_its_ticks_and_bars_on_under_its_venue() {
    let sink = Arc::new(RecordingSink::default());
    let dyn_sink: Arc<dyn DataClientSink> = sink.clone();
    let subs = vec![(1, quotes("BTC"), Phase::Awaiting)];
    let mut rig = Rig::over_label(
        "hyperliquid@testnet",
        Some(Venue::Hyperliquid),
        Box::new(NoDial),
        sink,
        dyn_sink,
        subs,
    );
    assert!(rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 }).is_none());
    let close = |sequence, interval: &str| StreamDown::BarClose {
        k: 7,
        sequence,
        interval: bar_interval(interval),
        bar: bar(60_000),
        close_ms: None,
    };
    rig.deliver(close(1, "1m"));
    // Its sender keys the tick under the venue the label opened (`hyperliquid`'s code): read under the session's
    // own expectation, it is taken, never refused as another venue's (the session would rebuild for ever).
    let body = keyed_body(7, Venue::Hyperliquid.code(), "BTC");
    let keyed = crate::binary_ticks::decode_stream_down_bound(&body, rig.sh.venue_code(), |k| {
        rig.state.binding(k)
    })
    .expect("a label's keyed tick decodes");
    rig.deliver(keyed);

    let closed: Vec<_> =
        rig.sink.closed_bars().into_iter().map(|(v, s, i, b)| (v, s, i, b.timestamp)).collect();
    assert_eq!(closed, [("hyperliquid".into(), "BTC".into(), "1m".into(), 60_000)]);
    let quoted: Vec<_> = rig.sink.quotes().into_iter().map(|(v, s, _)| (v, s)).collect();
    assert_eq!(quoted, [("hyperliquid".to_string(), "BTC".to_string())]);
}

/// **A `Gap` frame stamps both markers with the hole's own time.** The daemon names when the hole
/// opens (the last frame delivered before it); the client's clock is seconds later behind a slow
/// reader, and replay orders by stamp.
#[test]
fn a_gap_frame_stamps_both_markers_with_its_own_time_and_not_the_clock() {
    let mut rig = bound("A", 7);
    let opened = 1_700_000_000_123_i64;
    assert!(now_ms() > opened + 1_000_000, "the test clock must be well past the stamp");
    rig.deliver(StreamDown::Gap {
        k: 7,
        verb: StreamGapVerb::Quote,
        stream: StreamWordWire::Lane(StreamLabel::Quotes),
        dropped: 3,
        from_sequence: 1,
        to_sequence: 5,
        from_timestamp_ms: opened,
    });
    assert_eq!(
        rig.statuses(),
        vec![
            ("quotes".to_string(), StreamStatus::GapStart { at_timestamp_ms: opened }),
            ("quotes".to_string(), StreamStatus::Live { gap_started_timestamp_ms: Some(opened) }),
        ]
    );
}

/// **A sequence break with no `Gap` opens at the last frame delivered for that `(key, verb)`**: each
/// verb its own stamp, each frame kind its own source of one (a quote's `ts`, a trade's, a bar's, the
/// newest bar of a seed, a book update's).
#[test]
fn a_silent_sequence_break_opens_at_the_last_delivered_frames_own_stamp() {
    let mut rig = bound("A", 7);
    // Quotes 1, 2 then a jump to 9: the hole opens at quote 2's stamp, not at the survivor's.
    rig.deliver(StreamDown::Quote { k: 7, sequence: 1, quote: quote(1_000) });
    rig.deliver(StreamDown::Quote { k: 7, sequence: 2, quote: quote(2_000) });
    rig.deliver(StreamDown::Quote { k: 7, sequence: 9, quote: quote(9_000) });
    // A trade lane is its own verb: its stamp is not the quotes'.
    rig.deliver(StreamDown::Trade { k: 7, sequence: 1, trade: trade(3_000) });
    rig.deliver(StreamDown::Trade { k: 7, sequence: 5, trade: trade(8_000) });
    // A closed-bar lane, and a seed (stamped by its newest bar), and a book-update lane.
    rig.deliver(StreamDown::BarClose {
        k: 7,
        sequence: 1,
        interval: bar_interval("1m"),
        bar: bar(60_000),
        close_ms: None,
    });
    rig.deliver(StreamDown::BarClose {
        k: 7,
        sequence: 3,
        interval: bar_interval("1m"),
        bar: bar(180_000),
        close_ms: None,
    });
    rig.deliver(StreamDown::Seed {
        k: 7,
        sequence: 1,
        interval: bar_interval("5m"),
        bars: vec![bar(300_000), bar(600_000)],
        closes: Vec::new(),
    });
    rig.deliver(StreamDown::Seed {
        k: 7,
        sequence: 4,
        interval: bar_interval("5m"),
        bars: vec![bar(900_000)],
        closes: Vec::new(),
    });
    rig.deliver(StreamDown::BookDelta { k: 7, sequence: 1, update: Box::new(delta(7_000, 1)) });
    rig.deliver(StreamDown::BookDelta { k: 7, sequence: 6, update: Box::new(delta(7_900, 6)) });

    let opened: Vec<(String, i64)> = rig
        .statuses()
        .into_iter()
        .filter_map(|(stream, s)| match s {
            StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } => Some((stream, at_ts_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        vec![
            ("quotes".to_string(), 2_000),
            ("trades".to_string(), 3_000),
            ("1m".to_string(), 60_000),
            ("5m".to_string(), 600_000),
            ("book".to_string(), 7_000),
        ],
        "each hole opens at the last frame delivered before it"
    );
}

/// A folded `book` frame carries no time at all, so the arrival clock is the only stamp a hole in
/// that lane can have; it is still disclosed.
#[test]
fn a_hole_in_the_stampless_book_lane_falls_back_to_the_arrival_clock() {
    let mut rig = bound("A", 7);
    let before = now_ms();
    rig.deliver(StreamDown::Book {
        k: 7,
        sequence: 1,
        book: Box::new(vike_marketdata::L2Book::new(0.5)),
    });
    rig.deliver(StreamDown::Book {
        k: 7,
        sequence: 3,
        book: Box::new(vike_marketdata::L2Book::new(0.5)),
    });
    let after = now_ms();
    let opened: Vec<i64> = rig
        .statuses()
        .into_iter()
        .filter_map(|(_, s)| match s {
            StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } => Some(at_ts_ms),
            _ => None,
        })
        .collect();
    assert_eq!(opened.len(), 1);
    assert!(opened[0] >= before && opened[0] <= after, "{} not in [{before}, {after}]", opened[0]);
}

/// The `Live` dedup set (`live_sent`) only matters while a replay is outstanding: two replayed
/// subscriptions of one symbol and lane close that gap ONCE, and the set is emptied the moment none is
/// left replaying instead of keeping an entry per symbol the session ever replayed.
#[test]
fn the_live_dedup_set_is_emptied_once_no_replay_is_outstanding() {
    let replaying = || Phase::Replaying { gap_at: 5, retry: None };
    let mut rig = Rig::new(vec![(1, quotes("A"), replaying()), (2, quotes("A"), replaying())]);
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 3 });
    assert_eq!(rig.state.live_sent.len(), 1, "the second replay of the pair is still to come");
    rig.deliver(StreamDown::SubscribeOk { sid: 2, k: 3 });
    assert_eq!(
        rig.statuses(),
        vec![("quotes".to_string(), StreamStatus::Live { gap_started_timestamp_ms: Some(5) })],
        "two replays of one symbol and lane close the gap once"
    );
    assert!(rig.state.live_sent.is_empty(), "nothing is replaying, so nothing is deduplicated");
}

/// Frames in flight for a key whose symbol was unsubscribed are dropped QUIETLY (not counted as strays),
/// the key itself is gone, and a symbol subscribed again before the reader looked keeps its key.
#[test]
fn an_unsubscribed_symbols_key_is_dropped_and_its_late_frames_are_not_strays() {
    let mut rig = Rig::new(vec![
        (1, quotes("A"), Phase::Awaiting),
        (2, quotes("B"), Phase::Awaiting),
        (3, quotes("C"), Phase::Awaiting),
    ]);
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 1 });
    rig.deliver(StreamDown::SubscribeOk { sid: 2, k: 2 });
    rig.deliver(StreamDown::SubscribeOk { sid: 3, k: 3 });
    assert_eq!(rig.state.keys.len(), 3);
    assert_eq!(rig.sh.bound_keys.load(Ordering::Relaxed), 3);

    // A and B are unsubscribed; B is subscribed AGAIN (a new sid) before the reader looks.
    {
        let mut inner = lock(&rig.sh.inner);
        inner.subs.remove(&1);
        inner.subs.remove(&2);
        inner.retired.push("A".to_string());
        inner.retired.push("B".to_string());
        inner.subs.insert(4, Entry { op: quotes("B"), phase: Phase::Awaiting });
    }
    rig.sh.retire.store(true, Ordering::Release);
    trim_retired(&rig.sh, &mut rig.state);

    assert!(rig.state.keys.get(1).is_none(), "A's key was dropped");
    assert!(rig.state.keys.get(2).is_some(), "B was subscribed again: its key stays");
    assert!(rig.state.keys.get(3).is_some(), "C was never unsubscribed");
    assert_eq!(rig.sh.bound_keys.load(Ordering::Relaxed), 2);
    assert!(!rig.sh.retire.load(Ordering::Acquire), "the flag is taken");

    // A frame still in flight for A's old key: dropped, and not counted as a stray.
    rig.deliver(StreamDown::Quote { k: 1, sequence: 1, quote: quote(1) });
    assert!(rig.sink.recorded().is_empty(), "a frame for a dropped key reached the sink");
    assert_eq!(rig.state.unknown, 0, "a late frame for a retired key is not a stray");
    // A key the session never bound still is one.
    rig.deliver(StreamDown::Quote { k: 99, sequence: 1, quote: quote(1) });
    assert_eq!(rig.state.unknown, 1);
}

/// The memory of dropped keys is bounded too.
#[test]
fn the_memory_of_dropped_keys_is_bounded() {
    let n = RETIRED_KEYS + 20;
    let mut rig = Rig::new(Vec::new());
    for i in 0..n {
        let sid = i as u64 + 1;
        lock(&rig.sh.inner)
            .subs
            .insert(sid, Entry { op: quotes(&format!("S{i}")), phase: Phase::Awaiting });
        rig.deliver(StreamDown::SubscribeOk { sid, k: i as u32 + 1 });
    }
    assert_eq!(rig.state.keys.len(), n);
    {
        let mut inner = lock(&rig.sh.inner);
        inner.subs.clear();
        inner.retired = (0..n).map(|i| format!("S{i}")).collect();
    }
    trim_retired(&rig.sh, &mut rig.state);
    assert_eq!(rig.state.keys.len(), 0);
    assert_eq!(rig.state.retired.len(), RETIRED_KEYS, "the oldest tombstones fell off");
}

/// **A key id is its slot, so a peer's absurd id cannot size the reader.** A bind beyond `MAX_KEY_ID`, by
/// `SubscribeOk` or by `Key`, ends the session as a protocol fault and binds nothing.
#[test]
fn a_key_id_beyond_the_bound_is_a_protocol_fault() {
    let k = MAX_KEY_ID + 1;
    let mut rig = Rig::new(vec![(1, quotes("A"), Phase::Awaiting)]);
    let fault =
        |end: Option<End>| matches!(end, Some(End::Lost(why)) if why.contains("protocol fault"));
    assert!(fault(rig.deliver(StreamDown::SubscribeOk { sid: 1, k })), "by SubscribeOk");
    assert!(fault(rig.deliver(StreamDown::Key { k, symbol: "B".to_string() })), "by Key");
    assert_eq!(rig.state.keys.len(), 0);
    assert!(rig.state.keys.slots.is_empty(), "nothing was sized by the id");

    // Ids below it are bound at their slot, and a re-bind of one counts once.
    rig.deliver(StreamDown::Key { k: 5, symbol: "C".to_string() });
    rig.deliver(StreamDown::Key { k: 5, symbol: "C".to_string() });
    assert_eq!(rig.state.keys.len(), 1);
    assert_eq!(rig.state.keys.get(5).map(|key| key.symbol), Some(Symbol::new("C")));
    assert!(rig.state.keys.get(4).is_none() && rig.state.keys.get(6).is_none());
}

/// **A link loss opens each lane's gap at that lane's last delivered frame.** The loss is noticed late
/// (here by 30 ms; on a real link by a whole heartbeat deadline, or by a daemon queue tail abandoned
/// on `Bye(TooSlow)`), and the rows between the last delivered frame and the detection belong inside
/// the gap: a lane that delivered is stamped with its frame, a lane that delivered nothing with the
/// instant it was acknowledged, and a held entry never acknowledged in the session with the instant
/// the session opened. `Replaying` carries the same stamp the `GapStart` did, so the `Live` that closes
/// the gap echoes it.
#[test]
fn a_loss_opens_each_lane_at_its_last_delivered_frame_not_at_the_detection() {
    let trades = |symbol: &str| SubscriptionOperation::Trades { symbol: symbol.to_string() };
    let mut rig = Rig::new(vec![
        (1, quotes("A"), Phase::Awaiting),
        (2, trades("A"), Phase::Awaiting),
        (3, quotes("B"), Phase::Awaiting),
        (4, trades("NEVER"), Phase::Awaiting), // held, and never acknowledged in this session
    ]);
    rig.state.opened_ms = 1_234;
    let acknowledged_after = now_ms();
    for (sid, k) in [(1, 1), (2, 1), (3, 2)] {
        rig.deliver(StreamDown::SubscribeOk { sid, k });
    }
    let acknowledged_before = now_ms();
    rig.deliver(StreamDown::Quote { k: 1, sequence: 1, quote: quote(1_000) });
    rig.deliver(StreamDown::Trade { k: 1, sequence: 1, trade: trade(2_000) });
    lock(&rig.sh.inner).subs.get_mut(&4).unwrap().phase = Phase::Granted;

    std::thread::sleep(Duration::from_millis(30)); // the loss is noticed late
    let end = end_session(&rig.sh, &rig.state, End::Lost("test".to_string()));
    assert!(matches!(end, End::Lost(_)), "a loss is reconnected, not parked");

    let gaps: BTreeMap<(String, String), i64> = rig
        .sink
        .recorded()
        .into_iter()
        .filter_map(|c| match c {
            SinkCall::StreamStatus {
                symbol,
                stream,
                status: StreamStatus::GapStart { at_timestamp_ms: at_ts_ms },
                ..
            } => Some(((symbol, stream), at_ts_ms)),
            _ => None,
        })
        .collect();
    let at = |symbol: &str, word: &str| gaps[&(symbol.to_string(), word.to_string())];
    assert_eq!(gaps.len(), 4, "one GapStart per held (symbol, lane): {gaps:?}");
    assert_eq!(at("A", "quotes"), 1_000, "A's last delivered quote");
    assert_eq!(at("A", "trades"), 2_000, "A's last delivered trade");
    let silent = at("B", "quotes");
    assert!(
        silent >= acknowledged_after && silent <= acknowledged_before,
        "B delivered nothing: it opens where it was acknowledged, not at the detection ({silent})"
    );
    assert_eq!(at("NEVER", "trades"), 1_234, "a lane with no key falls back to the session's open");

    let inner = lock(&rig.sh.inner);
    for (sid, want) in [(1, 1_000), (2, 2_000), (4, 1_234)] {
        assert!(
            matches!(inner.subs[&sid].phase, Phase::Replaying { gap_at, .. } if gap_at == want),
            "sid {sid} replays under the stamp its GapStart carried"
        );
    }
}

/// **A transiently refused replay's retry waits, pinned verbatim before they moved onto the one ladder**
/// (`vike_venues::reconnect`'s `ReconnectBackoff`): the opener's reconnect delays, 250 ms doubling to 5 s here
/// (the gatewayhub's own), one step per refusal. Each wait is read off the retry it schedules, bracketed by the
/// clock before and after the frame, so no wait is slept.
#[test]
fn a_refused_replays_retry_waits_are_pinned_verbatim() {
    let mut rig = Rig::new(vec![(1, quotes("A"), Phase::Replaying { gap_at: 5, retry: None })]);
    for want in [250, 500, 1_000, 2_000, 4_000, 5_000, 5_000] {
        let before = Instant::now();
        rig.deliver(StreamDown::SubscribeError {
            sid: 1,
            err: StreamSubscriptionErrorKind::Subscribe("venue busy".into()),
            refusal_id: None,
        });
        let after = Instant::now();
        let at = rig.state.retry[&1];
        let want = Duration::from_millis(want);
        assert!(
            at - after <= want && want <= at - before,
            "the retry waits between {:?} and {:?}, not {want:?}",
            at - after,
            at - before
        );
    }
    assert!(matches!(lock(&rig.sh.inner).subs[&1].phase, Phase::Replaying { gap_at: 5, .. }));
}

/// A held subscription the daemon refused for good is said again (at `error`) once `DEAD_REMINDER` has
/// passed since it was last said, and not before; with none held there is nothing to say. (The log line
/// itself is the caller-visible half; this holds WHEN it is due.)
#[test]
fn a_dead_subscription_is_reminded_once_the_interval_passes_and_not_before() {
    let mut rig = Rig::new(vec![(1, quotes("A"), Phase::Replaying { gap_at: 5, retry: None })]);
    assert_eq!(rig.state.reminded, None, "nothing is dead yet");
    rig.deliver(StreamDown::SubscribeError {
        sid: 1,
        err: StreamSubscriptionErrorKind::Unsupported("the daemon dropped that lane".to_string()),
        refusal_id: None,
    });
    let said = rig.state.reminded.expect("the refusal starts the reminder clock");
    assert!(matches!(lock(&rig.sh.inner).subs[&1].phase, Phase::Dead));

    let almost = said + DEAD_REMINDER - Duration::from_secs(1);
    assert_eq!(remind_dead(&rig.sh, &mut rig.state, almost), 0, "not due yet");
    let due = said + DEAD_REMINDER;
    assert_eq!(remind_dead(&rig.sh, &mut rig.state, due), 1, "due: the one dead subscription");
    assert_eq!(
        remind_dead(&rig.sh, &mut rig.state, due + Duration::from_secs(1)),
        0,
        "said a second ago"
    );

    lock(&rig.sh.inner).subs.clear(); // the broker gave up on it
    assert_eq!(remind_dead(&rig.sh, &mut rig.state, due + 2 * DEAD_REMINDER), 0, "nothing held");
}

/// **The daemon superseding a conflatable frame is COUNTED and said, and is never a gap.** The daemon
/// numbers every frame before it decides what to drop, so a jump in a conflatable verb's `seq` is frames
/// it replaced (latest-wins) because this reader was behind. A live view needs no `GapStart` for that,
/// but a recorded `kind=depth` tape is thinner for it, so it is counted (`DataClientStream::conflated`)
/// and reported at `warn` at most once per `CONFLATION_REPORT`.
#[test]
fn a_skipped_conflatable_sequence_is_counted_and_said_and_is_not_a_gap() {
    let depth = |seq: u64, ts: i64| StreamDown::Depth {
        k: 7,
        sequence: seq,
        tick_size: 0.5,
        bids: Vec::new(),
        asks: Vec::new(),
        timestamp: ts,
    };
    let mut rig = bound("A", 7);
    for frame in [
        depth(1, 10),
        depth(5, 14), // 2, 3 and 4 were superseded
        StreamDown::Forming { k: 7, sequence: 2, interval: bar_interval("1m"), bar: bar(1) }, // 1 was
        StreamDown::Forming { k: 7, sequence: 3, interval: bar_interval("5m"), bar: bar(2) },
        StreamDown::Mark { k: 7, sequence: 1, price: 1.0, timestamp: 1 },
        StreamDown::Mark { k: 7, sequence: 2, price: 1.0, timestamp: 2 },
    ] {
        assert!(rig.deliver(frame).is_none());
    }
    assert_eq!(rig.sh.conflated.load(Ordering::Relaxed), 4, "3 depth + 1 forming superseded");
    let delivered = rig.sink.recorded();
    assert_eq!(delivered.len(), 6, "every frame that arrived reached the sink: {delivered:?}");
    assert!(rig.statuses().is_empty(), "a latest-wins skip is not a gap: {:?}", rig.statuses());

    // Said aloud: the new count, then nothing for CONFLATION_REPORT, then the next batch.
    let now = Instant::now();
    assert_eq!(report_conflated(&rig.sh, &mut rig.state, now), 4);
    assert_eq!(report_conflated(&rig.sh, &mut rig.state, now), 0, "nothing new");
    assert!(rig.deliver(depth(9, 18)).is_none()); // 6, 7 and 8 superseded
    assert_eq!(rig.sh.conflated.load(Ordering::Relaxed), 7);
    let soon = now + Duration::from_secs(1);
    assert_eq!(report_conflated(&rig.sh, &mut rig.state, soon), 0, "said a second ago");
    let later = now + CONFLATION_REPORT;
    assert_eq!(report_conflated(&rig.sh, &mut rig.state, later), 3);
}

// ---- The delivery class of a subscription (T8b) ------------------------------------------------------------

fn depth_op(symbol: &str) -> SubscriptionOperation {
    SubscriptionOperation::Depth { symbol: symbol.to_string() }
}

fn depth(k: u32, seq: u64, ts: i64) -> StreamDown {
    StreamDown::Depth {
        k,
        sequence: seq,
        tick_size: 0.5,
        bids: Vec::new(),
        asks: Vec::new(),
        timestamp: ts,
    }
}

fn class(k: u32, class: DataClientSinkDelivery) -> StreamDown {
    StreamDown::Delivery { k, lane: StreamLabel::Depth, class }
}

/// **A raised depth lane is checked for continuity from the daemon's marker, and its skips are no longer
/// conflation.** Before the marker a jump is the daemon superseding (counted, never a gap); after it a
/// jump with no `Gap` is a silent loss, disclosed with the stamp of the last frame delivered, and the
/// conflation counter does not move.
#[test]
fn a_raised_depth_lane_is_continuity_checked_from_the_marker_and_is_not_conflation() {
    let mut rig = Rig::new(vec![(1, depth_op("A"), Phase::Awaiting)]);
    assert!(rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 }).is_none());
    for frame in [depth(7, 1, 10), depth(7, 4, 40)] {
        assert!(rig.deliver(frame).is_none());
    }
    assert_eq!(rig.sh.conflated.load(Ordering::Relaxed), 2, "2 and 3 were superseded");

    // The marker: the 4 -> 10 jump before the first lossless frame is not held against the new rule.
    assert!(rig.deliver(class(7, DataClientSinkDelivery::Lossless)).is_none());
    for frame in [depth(7, 10, 100), depth(7, 11, 110)] {
        assert!(rig.deliver(frame).is_none());
    }
    assert!(rig.statuses().is_empty(), "{:?}", rig.statuses());
    assert_eq!(rig.sh.conflated.load(Ordering::Relaxed), 2, "a lossless lane is not conflation");

    // A silent jump is a hole opening at the last delivered snapshot's stamp.
    assert!(rig.deliver(depth(7, 14, 140)).is_none());
    assert_eq!(
        rig.statuses(),
        vec![
            ("depth".to_string(), StreamStatus::GapStart { at_timestamp_ms: 110 }),
            ("depth".to_string(), StreamStatus::Live { gap_started_timestamp_ms: Some(110) }),
        ]
    );
    assert_eq!(rig.sh.conflated.load(Ordering::Relaxed), 2);
}

/// The daemon's own `Gap` over the depth verb is a disclosed hole, and the frame after it chains.
#[test]
fn a_depth_gap_is_a_disclosed_hole_and_the_next_snapshot_chains_from_it() {
    let mut rig = Rig::new(vec![(1, depth_op("A"), Phase::Awaiting)]);
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 });
    rig.deliver(class(7, DataClientSinkDelivery::Lossless));
    rig.deliver(depth(7, 1, 10));
    rig.deliver(StreamDown::Gap {
        k: 7,
        verb: StreamGapVerb::Depth,
        stream: StreamWordWire::Lane(StreamLabel::Depth),
        dropped: 3,
        from_sequence: 1,
        to_sequence: 5,
        from_timestamp_ms: 10,
    });
    rig.deliver(depth(7, 5, 50));
    assert_eq!(
        rig.statuses(),
        vec![
            ("depth".to_string(), StreamStatus::GapStart { at_timestamp_ms: 10 }),
            ("depth".to_string(), StreamStatus::Live { gap_started_timestamp_ms: Some(10) }),
        ],
        "one disclosure for the Gap; seq 5 followed it with no second one"
    );
}

/// A relax hands the numbering back: the frames the daemon supersedes from then on are counted from
/// exactly the frame after the last lossless one, not from the start of the lane's life.
#[test]
fn a_relax_counts_conflation_from_the_last_lossless_frame_and_not_from_the_lanes_start() {
    let mut rig = Rig::new(vec![(1, depth_op("A"), Phase::Awaiting)]);
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 });
    rig.deliver(class(7, DataClientSinkDelivery::Lossless));
    for seq in 1..=30 {
        rig.deliver(depth(7, seq, i64::try_from(seq).unwrap() * 10));
    }
    rig.deliver(class(7, DataClientSinkDelivery::Conflatable));
    rig.deliver(depth(7, 31, 310));
    assert_eq!(rig.sh.conflated.load(Ordering::Relaxed), 0, "31 follows 30");
    rig.deliver(depth(7, 34, 340));
    assert_eq!(rig.sh.conflated.load(Ordering::Relaxed), 2, "32 and 33 were superseded");
    assert!(rig.statuses().is_empty());
}

/// A marker for a lane whose verbs are lossless already, or for a key this session never bound, does no
/// harm.
#[test]
fn a_marker_for_an_already_lossless_lane_or_an_unknown_key_is_harmless() {
    let mut rig = bound("A", 7);
    assert!(
        rig.deliver(StreamDown::Delivery {
            k: 7,
            lane: StreamLabel::Quotes,
            class: DataClientSinkDelivery::Control
        })
        .is_none()
    );
    rig.deliver(quote_frame(7, 1));
    rig.deliver(quote_frame(7, 2));
    assert!(
        rig.deliver(class(99, DataClientSinkDelivery::Lossless)).is_none(),
        "a stray key is counted, dropped"
    );
    assert!(rig.statuses().is_empty());
}

fn quote_frame(k: u32, seq: u64) -> StreamDown {
    StreamDown::Quote { k, sequence: seq, quote: quote(i64::try_from(seq).unwrap()) }
}

/// `set_delivery` remembers the floor per `(symbol, lane)`; the `Subscribe` builder reads it, and honours the
/// daemon's answer about the feature.
#[test]
fn the_sub_frame_carries_the_remembered_floor_only_when_the_daemon_serves_it() {
    let rig = Rig::new(Vec::new());
    lock(&rig.sh.inner)
        .floors
        .insert(("A".to_string(), StreamLabel::Depth), DataClientSinkDelivery::Lossless);
    let sub = |symbol: &str, op: SubscriptionOperation| match rig.sh.sub_frame(1, op) {
        StreamUp::Subscribe { class, .. } => (symbol.to_string(), class),
        other => panic!("{other:?}"),
    };
    assert_eq!(sub("A", depth_op("A")), ("A".to_string(), Some(DataClientSinkDelivery::Lossless)));
    assert_eq!(sub("B", depth_op("B")).1, None, "another symbol");
    assert_eq!(sub("A", quotes("A")).1, None, "another lane");
    lock(&rig.sh.inner).class_support = Some(false);
    assert_eq!(sub("A", depth_op("A")).1, None, "a daemon without the feature is sent none");
}

// ---- The tick pump (`SubscriptionOperation::Ticks`, wave 2 W5) -----------------------------------------------------------

fn ticks(symbol: &str) -> SubscriptionOperation {
    SubscriptionOperation::Ticks { symbol: symbol.to_string() }
}

/// **A pump names no grid, so its subscribe goes straight to the link** (here down, since this opener never dials):
/// the book's grid is the sender's (G4-b).
#[test]
fn subscribe_ticks_names_no_grid_and_asks_the_link() {
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut client =
        DataClientStream::new(NoDial, "binance", sink).expect("the reader thread starts");
    match client.subscribe_ticks("BTCUSDT.P") {
        Err(DataClientError::NotNow(text)) => {
            assert!(text.text().contains("link is down"), "the link check: {text}");
        }
        other => panic!("expected the down-link refusal, got {other:?}"),
    }
    client.shutdown();
}

/// **A link loss opens a pump's gap at its NEWEST delivered frame, whichever lane it was on.** The
/// pump is disclosed under the `"ticks"` word but its frames are quotes and trades, which stamp their
/// own lanes: reading only the `"ticks"` entry would open the gap at the acknowledgement however long
/// the pump had been delivering.
#[test]
fn a_loss_opens_a_pumps_gap_at_its_newest_frame_of_any_lane() {
    let mut rig = Rig::new(vec![(1, ticks("A"), Phase::Awaiting)]);
    rig.state.opened_ms = 1;
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 4 });
    rig.deliver(StreamDown::Quote { k: 4, sequence: 1, quote: quote(5_000) });
    rig.deliver(StreamDown::Trade { k: 4, sequence: 1, trade: trade(7_000) });
    rig.deliver(StreamDown::Quote { k: 4, sequence: 2, quote: quote(6_000) });
    std::thread::sleep(Duration::from_millis(20)); // the loss is noticed late

    let end = end_session(&rig.sh, &rig.state, End::Lost("test".to_string()));
    assert!(matches!(end, End::Lost(_)));
    assert_eq!(
        rig.statuses(),
        vec![("ticks".to_string(), StreamStatus::GapStart { at_timestamp_ms: 7_000 })],
        "one GapStart under the link word, at the newest frame any lane delivered"
    );
    assert!(
        matches!(lock(&rig.sh.inner).subs[&1].phase, Phase::Replaying { gap_at: 7_000, .. }),
        "the replay carries the stamp the GapStart did"
    );
}

/// **The replayed pump closes its gap under the same word.** The `SubscribeOk` of the new session echoes the
/// stamp the loss opened with, as every other lane does.
#[test]
fn a_replayed_pump_closes_its_gap_under_the_link_word() {
    let mut rig = Rig::new(vec![(1, ticks("A"), Phase::Replaying { gap_at: 7_000, retry: None })]);
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 2 });
    assert_eq!(
        rig.statuses(),
        vec![("ticks".to_string(), StreamStatus::Live { gap_started_timestamp_ms: Some(7_000) })]
    );
}

/// A sink that notes what the two trade-count verbs were handed (each bar's open and close) and what the time verbs
/// were (each bar's open).
#[derive(Default)]
struct CountNotes(Mutex<Vec<(&'static str, i64, Option<i64>)>>);

impl DataClientSink for CountNotes {
    fn seed_bars(&self, _: SeriesKey, bars: Vec<Bar>) {
        lock(&self.0).extend(bars.iter().map(|b| ("seed", b.timestamp, None)));
    }
    fn close_bar(&self, _: SeriesKey, bar: Bar) {
        lock(&self.0).push(("close", bar.timestamp, None));
    }
    fn seed_count_bars(&self, _: SeriesKey, bars: Vec<Bar>, closes: Vec<i64>) {
        let seeded = bars.iter().zip(closes).map(|(b, c)| ("seed", b.timestamp, Some(c)));
        lock(&self.0).extend(seeded);
    }
    fn close_count_bar(&self, _: SeriesKey, bar: Bar, close_ms: i64) {
        lock(&self.0).push(("close", bar.timestamp, Some(close_ms)));
    }
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, _: InstrumentKey, _: TickQuote) {}
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<vike_marketdata::L2Book>) {}
}

/// **A trade-count bar's close goes on through the count verbs**: a `Seed` with `closes` and a `BarClose` with
/// `close_ms` reach `seed_count_bars` / `close_count_bar` with each bar's own close, and a time bar's frames (no
/// close) reach `seed_bars` / `close_bar` as before.
#[test]
fn a_count_bars_close_reaches_the_count_verbs_and_a_time_bar_the_time_verbs() {
    let notes = Arc::new(CountNotes::default());
    let sink: Arc<dyn DataClientSink> = Arc::clone(&notes) as Arc<dyn DataClientSink>;
    let mut rig = Rig::over(
        Box::new(NoDial),
        Arc::new(RecordingSink::default()),
        sink,
        vec![(1, quotes("A"), Phase::Awaiting)],
    );
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 3 });
    let seed = |sequence, interval: &str, closes: Vec<i64>| StreamDown::Seed {
        k: 3,
        sequence,
        interval: bar_interval(interval),
        bars: vec![bar(10), bar(20)],
        closes,
    };
    rig.deliver(seed(1, "60t", vec![15, 25]));
    rig.deliver(seed(2, "1m", Vec::new()));
    let close = |sequence, interval: &str, close_ms| StreamDown::BarClose {
        k: 3,
        sequence,
        interval: bar_interval(interval),
        bar: bar(30),
        close_ms,
    };
    rig.deliver(close(1, "60t", Some(35)));
    rig.deliver(close(2, "1m", None));
    assert_eq!(
        *lock(&notes.0),
        [
            ("seed", 10, Some(15)),
            ("seed", 20, Some(25)),
            ("seed", 10, None),
            ("seed", 20, None),
            ("close", 30, Some(35)),
            ("close", 30, None),
        ]
    );
}

/// A sink that panics on a quote and forwards statuses to a recording sink.
struct PanicsOnQuote(Arc<RecordingSink>);

impl DataClientSink for PanicsOnQuote {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn trade(&self, _: InstrumentKey, _: TickTrade) {}
    fn book(&self, _: InstrumentKey, _: Arc<vike_marketdata::L2Book>) {}

    fn quote(&self, _: InstrumentKey, _quote: TickQuote) {
        panic!("a strategy sink blew up");
    }

    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.0.stream_status(venue, symbol, stream, status);
    }
}

/// **A panic in any lane of a pump ends the whole pump subscription**, disclosed under its own link
/// word and told to the daemon: leaving it held would stream into a lane that now drops everything,
/// with no `GapStart` ever shown.
#[test]
fn a_panic_in_a_pumps_quote_lane_ends_the_pump_with_a_gap_under_the_link_word() {
    let rec = Arc::new(RecordingSink::default());
    let panicking: Arc<dyn DataClientSink> = Arc::new(PanicsOnQuote(Arc::clone(&rec)));
    let mut rig = Rig::over(
        Box::new(NoDial),
        Arc::clone(&rec),
        panicking,
        vec![(1, ticks("A"), Phase::Awaiting)],
    );
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 4 });
    assert_eq!(lock(&rig.sh.inner).subs.len(), 1);
    rig.deliver(StreamDown::Quote { k: 4, sequence: 1, quote: quote(5_000) });
    assert!(lock(&rig.sh.inner).subs.is_empty(), "the pump subscription is no longer held");
    assert_eq!(
        rig.statuses(),
        vec![("ticks".to_string(), StreamStatus::GapStart { at_timestamp_ms: 5_000 })],
        "the loss is disclosed under the pump's own word, where its last frame left off"
    );
}

// ---- The reader over a real socket: read-ahead ---------------------------------------------------

/// An opener whose retry backoff is so long that no retry comes due inside a test.
struct LongBackoff;

impl StreamOpener for LongBackoff {
    fn addr(&self) -> &str {
        NoDial.addr()
    }

    fn peer(&self) -> &'static str {
        NoDial.peer()
    }

    fn limits(&self) -> crate::opener::StreamLimits {
        NoDial.limits()
    }

    fn timings(&self) -> crate::opener::StreamTimings {
        crate::opener::StreamTimings {
            reconnect_base: Duration::from_secs(60),
            reconnect_max: Duration::from_secs(60),
            ..NoDial.timings()
        }
    }

    fn failure_text(&self, e: &std::io::Error) -> String {
        NoDial.failure_text(e)
    }

    fn open(&self, venue: &str, observe: &dyn Fn(&TcpStream)) -> io::Result<StreamConnection> {
        NoDial.open(venue, observe)
    }
}

/// A `serve` on a loopback socket: the thread running it and the peer's end.
fn served(rig: &Rig) -> (std::thread::JoinHandle<End>, TcpStream) {
    served_with_heartbeat(rig, Duration::from_secs(30))
}

fn served_with_heartbeat(
    rig: &Rig,
    heartbeat: Duration,
) -> (std::thread::JoinHandle<End>, TcpStream) {
    served_with(rig, heartbeat, false, false)
}

/// [`served_with_heartbeat`] on a peer that serves funding frames (`StreamConnection::funding`) and fill frames
/// (`StreamConnection::bar_fill`) or not.
fn served_with(
    rig: &Rig,
    heartbeat: Duration,
    funding: bool,
    bar_fill: bool,
) -> (std::thread::JoinHandle<End>, TcpStream) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let client = TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
    let (peer, _) = listener.accept().expect("accept");
    peer.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
    let data_stream = StreamConnection {
        stream: client,
        session: 1,
        epoch: 1,
        heartbeat,
        delivery_class: true,
        funding,
        bar_fill,
        codec: vike_hub_protocol::frame::BodyCodec::Json,
    };
    let sh = Arc::clone(&rig.sh);
    (std::thread::spawn(move || serve(&sh, data_stream)), peer)
}

/// **A peer that serves funding frames is asked for them FIRST, and its funding frame reaches the sink.**
/// The ask precedes the replayed `Subscribe`, so no funding frame of a replayed key can come before it; a peer
/// that does not serve them is asked nothing (the first frame of every other test here is a `Subscribe`).
#[test]
fn a_funding_peer_is_asked_before_the_replay_and_its_funding_frame_is_delivered() {
    let rig = Rig::new(vec![(1, quotes("AAA"), Phase::Replaying { gap_at: 0, retry: None })]);
    let (reader, mut peer) = served_with(&rig, Duration::from_secs(30), true, false);
    let first: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the funding ask");
    assert_eq!(first, StreamUp::Funding);
    let up: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the replayed Subscribe");
    assert!(matches!(up, StreamUp::Subscribe { sid: 1, .. }), "{up:?}");
    let funding = vike_marketdata::FundingRate {
        timestamp: 7,
        symbol: String::new(),
        rate: 0.0001,
        interval_ms: Some(28_800_000),
        next_timestamp: Some(28_800_000),
        predicted: None,
        price: None,
    };
    let mut bytes = crate::frame::encode_capped(&StreamDown::SubscribeOk { sid: 1, k: 1 }, 1 << 20)
        .expect("encode");
    bytes.extend(
        crate::frame::encode_capped(
            &StreamDown::Funding { k: 1, sequence: 1, funding: funding.clone() },
            1 << 20,
        )
        .expect("encode"),
    );
    io::Write::write_all(&mut peer, &bytes).expect("one write");
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.sink.fundings().is_empty() {
        assert!(Instant::now() < deadline, "no funding arrived");
        std::thread::sleep(Duration::from_millis(5));
    }
    let got = rig.sink.fundings();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].1.as_str(), &got[0].2), ("AAA", &funding), "keyed to the bound symbol");
    drop(peer);
    reader.join().expect("reader");
}

/// **A peer that serves fill frames is asked for them before the replay** (`StreamConnection::bar_fill`, MOM-6), as a
/// funding peer is; a peer that does not serve them is asked nothing, and sends each missed close as a `BarClose`.
#[test]
fn a_bar_fill_peer_is_asked_for_fills_before_the_replay() {
    let rig = Rig::new(vec![(1, quotes("AAA"), Phase::Replaying { gap_at: 0, retry: None })]);
    let (reader, mut peer) = served_with(&rig, Duration::from_secs(30), false, true);
    let first: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the fill ask");
    assert_eq!(first, StreamUp::BarFill);
    let up: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the replayed Subscribe");
    assert!(matches!(up, StreamUp::Subscribe { sid: 1, .. }), "{up:?}");
    drop(peer);
    reader.join().expect("reader");
}

/// **A fill over the sender's frame ceiling crosses the tube as consecutive parts and reaches the sink as ONE fill**
/// (MOM-6, V4): the writer splits it and never cuts it, every part on the fill's one close sequence; the reader holds
/// the parts until the last and hands the whole fill, oldest first, in one `fill_bars`, and the live close after it
/// follows on the next close sequence with no hole. Sender, queue, writer, socket and reader are the production ones.
#[test]
fn a_fill_split_over_two_frames_reaches_the_sink_as_one_fill() {
    use crate::queue::StreamQueueLimits;
    use crate::sink::{DataClientSinkStream, StreamSinkLimits};
    use crate::writer::{StreamWriterConfig, run_writer};

    let op = SubscriptionOperation::Bars { symbol: "AAA".into(), interval: bar_interval("1m") };
    let rig = Rig::new(vec![(1, op, Phase::Awaiting)]);
    let (reader, peer) = served(&rig);
    // The sender's half of the session: its subscriber asked for fills (`StreamUp::BarFill`).
    let queue = StreamQueueLimits { bytes: 1 << 22, frames: 1 << 10, control_frames: 64 };
    let sender = DataClientSinkStream::new(
        "binance",
        StreamSinkLimits { queue, max_keys: 8, max_unsolicited: 2 },
    );
    sender.carry_bar_fill();
    let opened = sender.open_sub("AAA").expect("open");
    sender.sub_ok(1, "AAA", opened);
    let series = SeriesKey::from_words("binance", "AAA", "1m").expect("a series");
    let bars: Vec<Bar> = (1..=40).map(|i| bar(i * 60_000)).collect();
    let whole = StreamDown::BarFill {
        k: opened.k,
        sequence: 1,
        interval: bar_interval("1m"),
        bars: bars.clone(),
        more: false,
    };
    let whole = serde_json::to_vec(&whole).expect("encode").len();
    // Half the whole fill's frame and some: no single frame can carry it, two parts can.
    let ceiling = u32::try_from(whole / 2 + 64).expect("a small ceiling");
    assert!(whole > ceiling as usize);
    sender.fill_bars(series, bars.clone());
    sender.close_bar(series, bar(41 * 60_000));
    let config = StreamWriterConfig {
        heartbeat: Duration::from_secs(600),
        lapse_budget: 8,
        lapse_window: Duration::from_secs(600),
        lapse_episode: Duration::from_secs(1),
        down_frame_ceiling_bytes: ceiling,
        codec: BodyCodec::Json,
    };
    let writer = {
        let sender = sender.clone();
        std::thread::spawn(move || run_writer(peer, &sender, config, 1))
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.sink.closed_bars().is_empty() {
        assert!(Instant::now() < deadline, "the close never arrived: {:?}", rig.sink.calls());
        std::thread::sleep(Duration::from_millis(5));
    }
    // Read before the session ends: its end opens the link-loss hole every session's end does.
    let statuses = rig.statuses();
    sender.finish(None);
    writer.join().expect("writer");
    reader.join().expect("reader");

    let calls = rig.sink.recorded();
    let data: Vec<&SinkCall> = calls
        .iter()
        .filter(|c| matches!(c, SinkCall::FillBars { .. } | SinkCall::CloseBar { .. }))
        .collect();
    match data.as_slice() {
        [
            SinkCall::FillBars { symbol, interval, bars: got, .. },
            SinkCall::CloseBar { bar: close, .. },
        ] => {
            assert_eq!((symbol.as_str(), interval.as_str()), ("AAA", "1m"));
            assert_eq!(got, &bars, "the whole fill, oldest first, in one call");
            assert_eq!(close.timestamp, 41 * 60_000);
        }
        other => panic!("one fill, then the close: {other:?}"),
    }
    assert!(
        !statuses.iter().any(|(_, s)| matches!(s, StreamStatus::GapStart { .. })),
        "no hole: {statuses:?}"
    );
}

/// **A keyed binary quote among codec-form frames reaches the sink with the values its codec twin carries, and no
/// ask comes first.** The receiver reads either body on every frame (`crate::frame::read_down_capped`), and a
/// codec-form quote that left its key's name out is handed on under that name.
#[test]
fn a_binary_quote_is_delivered_like_a_codec_one_with_no_ask() {
    let rig = Rig::new(vec![(1, quotes("AAA"), Phase::Replaying { gap_at: 0, retry: None })]);
    let (reader, mut peer) = served(&rig);
    let up: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the replayed Subscribe");
    assert!(matches!(up, StreamUp::Subscribe { sid: 1, .. }), "{up:?}");
    let quote = |bid: f64| TickQuote {
        timestamp: 1_763_500_000_123,
        local_timestamp: 1_763_500_000_125,
        bid,
        ask: bid + 0.1,
        bid_size: 0.003,
        ask_size: 1.25,
        symbol: "AAA".into(),
    };
    let mut bytes = crate::frame::encode_capped(&StreamDown::SubscribeOk { sid: 1, k: 1 }, 1 << 20)
        .expect("encode");
    let mut json = StreamDown::Quote { k: 1, sequence: 1, quote: quote(97_123.4) };
    assert!(crate::keyed::mark(&mut json, Symbol::new("AAA")));
    bytes.extend(crate::frame::encode_capped(&json, 1 << 20).expect("encode"));
    let binary = StreamDown::Quote { k: 1, sequence: 2, quote: quote(97_123.5) };
    let (code, name) = (Venue::Binance.code(), Some(Symbol::new("AAA")));
    assert!(crate::binary_ticks::encode_keyed_tick_into(&mut bytes, &binary, 1 << 20, code, name));
    io::Write::write_all(&mut peer, &bytes).expect("one write");
    let deadline = Instant::now() + Duration::from_secs(5);
    while quotes_recorded(&rig) < 2 {
        assert!(Instant::now() < deadline, "the two quotes did not arrive");
        std::thread::sleep(Duration::from_millis(5));
    }
    let got: Vec<TickQuote> = rig
        .sink
        .recorded()
        .into_iter()
        .filter_map(|c| match c {
            SinkCall::Quote { quote, .. } => Some(quote),
            _ => None,
        })
        .collect();
    assert_eq!(got, vec![quote(97_123.4), quote(97_123.5)], "both bodies, in order");
    drop(peer);
    reader.join().expect("reader");
}

fn quotes_recorded(rig: &Rig) -> usize {
    rig.sink.recorded().iter().filter(|c| matches!(c, SinkCall::Quote { .. })).count()
}

/// **Frames that arrive together are all delivered, in order, from one read.** The peer writes a
/// `SubscribeOk` and three quotes in one segment; the buffered reader hands each to the sink.
#[test]
fn frames_that_arrive_in_one_segment_are_each_delivered_in_order() {
    let rig = Rig::new(vec![(1, quotes("AAA"), Phase::Replaying { gap_at: 0, retry: None })]);
    let (reader, mut peer) = served(&rig);
    let up: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the replayed Subscribe");
    assert!(matches!(up, StreamUp::Subscribe { sid: 1, .. }), "{up:?}");
    let mut bytes = crate::frame::encode_capped(&StreamDown::SubscribeOk { sid: 1, k: 1 }, 1 << 20)
        .expect("encode");
    for seq in 1..=3 {
        bytes.extend(crate::frame::encode_capped(&quote_frame(1, seq), 1 << 20).expect("encode"));
    }
    io::Write::write_all(&mut peer, &bytes).expect("one write");
    let deadline = Instant::now() + Duration::from_secs(5);
    while quotes_recorded(&rig) < 3 {
        assert!(Instant::now() < deadline, "only {} of 3 quotes arrived", quotes_recorded(&rig));
        std::thread::sleep(Duration::from_millis(5));
    }
    let ts: Vec<i64> = rig
        .sink
        .recorded()
        .iter()
        .filter_map(|c| match c {
            SinkCall::Quote { quote, .. } => Some(quote.timestamp),
            _ => None,
        })
        .collect();
    assert_eq!(ts, [1, 2, 3]);
    drop(peer);
    reader.join().expect("reader");
}

/// **A frame already read ahead is not left waiting for a retry's backoff.** A refused replay has a
/// retry pending (60 s here); the reader then waits on the socket with a `peek` so the retry can wake
/// it, and a `peek` cannot see bytes the buffer has already taken. The quote that arrived in the same
/// segment as the `SubscribeError` must still be delivered at once.
#[test]
fn a_frame_read_ahead_is_delivered_while_a_retry_is_pending() {
    let rig = Rig::with_opener(
        Box::new(LongBackoff),
        vec![
            (1, quotes("AAA"), Phase::Replaying { gap_at: 0, retry: None }),
            (2, quotes("BBB"), Phase::Replaying { gap_at: 0, retry: None }),
        ],
    );
    let (reader, mut peer) = served(&rig);
    for _ in 0..2 {
        let up: StreamUp = read_capped(&mut peer, 64 * 1024).expect("a replayed Subscribe");
        assert!(matches!(up, StreamUp::Subscribe { .. }), "{up:?}");
    }
    let mut bytes = Vec::new();
    for frame in [
        StreamDown::SubscribeOk { sid: 1, k: 1 },
        StreamDown::SubscribeError {
            sid: 2,
            err: StreamSubscriptionErrorKind::Subscribe("venue busy".into()),
            refusal_id: None,
        },
        quote_frame(1, 1),
        quote_frame(1, 2),
    ] {
        bytes.extend(crate::frame::encode_capped(&frame, 1 << 20).expect("encode"));
    }
    io::Write::write_all(&mut peer, &bytes).expect("one write");
    let deadline = Instant::now() + Duration::from_secs(5);
    while quotes_recorded(&rig) < 2 {
        assert!(
            Instant::now() < deadline,
            "{} of 2 quotes arrived: the reader waited on a retry with a frame in its buffer",
            quotes_recorded(&rig)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(peer);
    reader.join().expect("reader");
}

// ---- The reader over a real socket: the silence deadline after a retry wait ---------------------

/// The silence deadline of the retry-wait tests (`stream_read_floor`; their heartbeat is 100 ms, so
/// `stream_deadline` is the floor), and a retry backoff far shorter than it. Five seconds, so the late
/// answer 600 ms after the retry lands inside it however long a loaded box holds the test thread
/// (at 1.5 s that was 800 ms).
const RETRY_WAIT_DEADLINE: Duration = Duration::from_secs(5);

/// An opener whose refused replay comes due again after 100 ms, inside a 5 s silence deadline.
struct ShortRetry;

impl StreamOpener for ShortRetry {
    fn addr(&self) -> &str {
        NoDial.addr()
    }

    fn peer(&self) -> &'static str {
        NoDial.peer()
    }

    fn limits(&self) -> crate::opener::StreamLimits {
        NoDial.limits()
    }

    fn timings(&self) -> crate::opener::StreamTimings {
        crate::opener::StreamTimings {
            stream_read_floor: RETRY_WAIT_DEADLINE,
            reconnect_base: Duration::from_millis(100),
            reconnect_max: Duration::from_millis(100),
            ..NoDial.timings()
        }
    }

    fn failure_text(&self, e: &std::io::Error) -> String {
        NoDial.failure_text(e)
    }

    fn open(&self, venue: &str, observe: &dyn Fn(&TcpStream)) -> io::Result<StreamConnection> {
        NoDial.open(venue, observe)
    }
}

/// A session with one replay the peer refuses transiently, taken to the moment the retry has been
/// sent again: the instant the refusal was written, and the peer.
fn after_a_retry_is_sent_again() -> (Rig, std::thread::JoinHandle<End>, TcpStream, Instant) {
    let rig = Rig::with_opener(
        Box::new(ShortRetry),
        vec![(1, quotes("AAA"), Phase::Replaying { gap_at: 0, retry: None })],
    );
    let (reader, mut peer) = served_with_heartbeat(&rig, Duration::from_millis(100));
    let up: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the replayed Subscribe");
    assert!(matches!(up, StreamUp::Subscribe { sid: 1, .. }), "{up:?}");
    let refused = crate::frame::encode_capped(
        &StreamDown::SubscribeError {
            sid: 1,
            err: StreamSubscriptionErrorKind::Subscribe("venue busy".into()),
            refusal_id: None,
        },
        1 << 20,
    )
    .expect("encode");
    let refused_at = Instant::now();
    io::Write::write_all(&mut peer, &refused).expect("the refusal");
    let again: StreamUp = read_capped(&mut peer, 64 * 1024).expect("the retried Subscribe");
    assert!(matches!(again, StreamUp::Subscribe { sid: 1, .. }), "{again:?}");
    (rig, reader, peer, refused_at)
}

/// **A retry that has come due does not leave the wait's short read timeout armed.** The reader waits
/// for a due retry on a short socket timeout; once the retry is sent and no other is pending, the next
/// read must wait out the session's silence deadline, not the few milliseconds the wait had left. The
/// peer answers 600 ms after the retry, far inside the 5 s deadline: the session must survive it.
#[test]
fn a_frame_after_a_due_retry_arrives_inside_the_deadline_and_the_session_survives() {
    let (rig, reader, mut peer, _) = after_a_retry_is_sent_again();
    std::thread::sleep(Duration::from_millis(600));
    assert!(
        !reader.is_finished(),
        "the session ended on the retry wait's short timeout, 600 ms into a 5 s silence deadline"
    );
    let mut bytes = crate::frame::encode_capped(&StreamDown::SubscribeOk { sid: 1, k: 1 }, 1 << 20)
        .expect("encode");
    bytes.extend(crate::frame::encode_capped(&quote_frame(1, 1), 1 << 20).expect("encode"));
    io::Write::write_all(&mut peer, &bytes).expect("the late answer");
    let deadline = Instant::now() + Duration::from_secs(5);
    while quotes_recorded(&rig) < 1 {
        assert!(Instant::now() < deadline, "the late quote never arrived");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(peer);
    match reader.join().expect("reader") {
        End::Lost(why) => assert!(!why.contains("no frame for"), "{why}"),
        End::Stopped | End::Parked => panic!("the session ended without a loss"),
    }
}

/// **The deadline is unchanged: a peer silent after the retry is dropped at it.** The same session, the
/// peer says nothing more: the session ends as silent, not before the 5 s deadline (counted from the
/// last frame, the refusal) and not long after it.
#[test]
fn a_peer_silent_after_a_due_retry_is_dropped_at_the_deadline() {
    let (_rig, reader, peer, refused_at) = after_a_retry_is_sent_again();
    while !reader.is_finished() {
        assert!(
            refused_at.elapsed() < RETRY_WAIT_DEADLINE + Duration::from_secs(4),
            "a silent peer was never dropped"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let elapsed = refused_at.elapsed();
    match reader.join().expect("reader") {
        End::Lost(why) => assert!(why.contains("no frame for"), "{why}"),
        End::Stopped | End::Parked => panic!("the session ended without a loss"),
    }
    assert!(
        elapsed >= RETRY_WAIT_DEADLINE.mul_f64(0.9),
        "dropped after {elapsed:?}, before the {RETRY_WAIT_DEADLINE:?} silence deadline"
    );
    drop(peer);
}

// ---- the first dial's wait is the opener's to state (W12c) -----------------------------------------------------

/// An opener whose dial blocks until the test opens its gate, then fails with a fixed, recognisable reason.
/// `first_wait` is what it states for [`StreamOpener::first_dial_wait`]; its ack wait is the short `sub_reply`.
struct GatedDial {
    gate: Mutex<std::sync::mpsc::Receiver<()>>,
    first_wait: Option<Duration>,
    sub_reply: Duration,
}

impl StreamOpener for GatedDial {
    fn addr(&self) -> &str {
        "127.0.0.1:1"
    }

    fn peer(&self) -> &'static str {
        NoDial.peer()
    }

    fn limits(&self) -> crate::opener::StreamLimits {
        NoDial.limits()
    }

    fn timings(&self) -> crate::opener::StreamTimings {
        crate::opener::StreamTimings { sub_reply: self.sub_reply, ..NoDial.timings() }
    }

    fn first_dial_wait(&self, _venue: &str) -> Option<Duration> {
        self.first_wait
    }

    fn failure_text(&self, e: &std::io::Error) -> String {
        format!("gatewayhub {}: {e}", self.addr())
    }

    fn open(&self, _venue: &str, _observe: &dyn Fn(&TcpStream)) -> io::Result<StreamConnection> {
        // Blocks until the test lets the handshake "finish" (a message, or the sender dropped), then refuses.
        let _ = lock(&self.gate).recv();
        Err(io::Error::other("the scripted handshake ended in a refusal"))
    }
}

fn gated(first_wait: Option<Duration>) -> (DataClientStream, std::sync::mpsc::Sender<()>) {
    let (open_gate, gate) = std::sync::mpsc::channel();
    let opener = GatedDial {
        gate: Mutex::new(gate),
        first_wait,
        // Short on purpose: it is what the DEFAULT first-dial wait narrows to.
        sub_reply: Duration::from_millis(100),
    };
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let client = DataClientStream::new(opener, "ctrader", sink).expect("a reader thread");
    // The client first: a binding made later is dropped EARLIER, and the gate must close before the client is
    // dropped (its drop joins a reader that may be parked on the gate), even when an assertion fails.
    (client, open_gate)
}

/// **A slow first dial is waited for as long as its opener says** (a credentialed stream's open carries the
/// venue's handshake, up to 12 s for ctrader): the default wait is the engine's 2 s narrowed to the ack wait
/// (here 100 ms), so a handshake still running reads a transient `not dialled yet` and the caller's start is
/// refused, while an opener that states a longer wait is still waiting when the handshake finishes and the
/// caller reads the dial's own words. The dial is gated, so nothing here depends on a clock.
#[test]
fn a_slow_first_dial_is_waited_for_as_long_as_the_opener_states() {
    // The engine's default: the dial is still running when the (short) wait ends.
    let (mut client, open_gate) = gated(None);
    let started = Instant::now();
    let early =
        client.subscribe_quotes(Symbol::new("EURUSD")).expect_err("the dial has not finished");
    // A link refusal is NOT NOW, by its variant.
    let DataClientError::NotNow(text) = early else { panic!("{early:?}") };
    assert!(text.text().contains("not dialled yet"), "the dial was still in flight: {text}");
    assert!(started.elapsed() < Duration::from_secs(5), "the default wait is short");
    drop(open_gate);
    drop(client);

    // The opener's own, long wait: the subscribe is parked on the dial, the handshake finishes (refused), and
    // the caller reads THAT outcome, not "not dialled yet".
    let (mut client, open_gate) = gated(Some(Duration::from_secs(60)));
    let subscriber = std::thread::spawn(move || {
        let r = client.subscribe_quotes(Symbol::new("EURUSD"));
        (client, r)
    });
    open_gate.send(()).expect("open the gate");
    let (client, late) = subscriber.join().expect("the subscribe returns");
    // The reader's retry would block on the gate again: close it before the client is dropped (a drop joins).
    drop(open_gate);
    let DataClientError::NotNow(text) = late.expect_err("the handshake refused") else {
        panic!("a link refusal")
    };
    assert!(
        text.text().contains("the scripted handshake ended in a refusal")
            && !text.text().contains("not dialled yet"),
        "the subscribe waited for the dial and reports its outcome: {text}"
    );
    drop(client);
}

/// The strategy lane's shape (`crates/vike-datahub-client/src/strat.rs`'s `StreamOpenerStrategyLane`): an opener whose
/// daemon is the DATAHUB, with [`NoDial`]'s numbers.
struct DatahubNoDial;

impl StreamOpener for DatahubNoDial {
    fn addr(&self) -> &str {
        NoDial.addr()
    }

    fn peer(&self) -> &'static str {
        "datahub"
    }

    fn limits(&self) -> crate::opener::StreamLimits {
        NoDial.limits()
    }

    fn timings(&self) -> crate::opener::StreamTimings {
        NoDial.timings()
    }

    fn failure_text(&self, e: &std::io::Error) -> String {
        format!("datahub {}: {e}", self.addr())
    }

    fn open(&self, venue: &str, observe: &dyn Fn(&TcpStream)) -> io::Result<StreamConnection> {
        NoDial.open(venue, observe)
    }
}

/// **The engine's own refusals name the daemon its opener dials.** On the strategy lane that is the datahub, and
/// a tradehub operator told "gatewayhub" goes to look at the wrong daemon. On the gatewayhub's own lane the text
/// is byte-identical to what it always was (the old sentence, pinned whole).
#[test]
fn a_refusal_names_the_daemon_the_opener_dials() {
    let long = "X".repeat(2000);
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut gateway =
        DataClientStream::new(NoDial, "binance", Arc::clone(&sink)).expect("a reader thread");
    let Err(DataClientError::Subscribe(text)) = gateway.subscribe_quotes(Symbol::new(&long)) else {
        panic!("a framing refusal")
    };
    assert_eq!(
        text.text(),
        "gatewayhub: a symbol of 2000 bytes exceeds the 1024-byte framing guard; pass the venue's own \
         spelling"
    );
    let mut datahub =
        DataClientStream::new(DatahubNoDial, "binance", sink).expect("a reader thread");
    let Err(DataClientError::Subscribe(text)) = datahub.subscribe_quotes(Symbol::new(&long)) else {
        panic!("a framing refusal")
    };
    assert!(text.text().starts_with("datahub: ") && !text.text().contains("gatewayhub"), "{text}");
}

/// A daemon that refuses every stream SESSION: by its cap (`capped`, the refusal frame's cap id read by the opener),
/// or with an older daemon's words (`older`), with [`NoDial`]'s numbers.
struct CappedDial {
    older: bool,
}

impl StreamOpener for CappedDial {
    fn addr(&self) -> &str {
        NoDial.addr()
    }

    fn peer(&self) -> &'static str {
        NoDial.peer()
    }

    fn limits(&self) -> crate::opener::StreamLimits {
        NoDial.limits()
    }

    fn timings(&self) -> crate::opener::StreamTimings {
        NoDial.timings()
    }

    fn failure_text(&self, e: &std::io::Error) -> String {
        NoDial.failure_text(e)
    }

    fn open(&self, _venue: &str, _observe: &dyn Fn(&TcpStream)) -> io::Result<StreamConnection> {
        let text = "gatewayhub: already serving 3 stream sessions (the daemon's cap)";
        Err(if self.older {
            io::Error::other(crate::legacy::older_cap_text(text))
        } else {
            io::Error::other(crate::opener::StreamOpenCapped(text.to_string()))
        })
    }
}

/// **A session refused by a cap makes every subscribe a `Cap`, never a `NotNow`**: a caller that restarts itself on
/// a not-now (the tradehub's late arm) must never restart on a cap, which only an operator mends. The class is read
/// off the opener's TYPE, and off an older daemon's words in `crate::legacy` alone.
#[test]
fn a_session_refused_by_a_cap_answers_every_subscribe_with_a_cap() {
    for older in [false, true] {
        let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
        let mut client =
            DataClientStream::new(CappedDial { older }, "binance", sink).expect("a reader thread");
        let refused =
            client.subscribe_quotes(Symbol::new("BTCUSDT")).expect_err("the session is refused");
        let DataClientError::Cap(text) = refused else { panic!("older {older}: {refused:?}") };
        assert!(text.text().contains("3 stream sessions"), "the daemon's words are kept: {text}");
    }
    // The opener that never dials is a link that is down: not now.
    let sink: Arc<dyn DataClientSink> = Arc::new(RecordingSink::default());
    let mut client = DataClientStream::new(NoDial, "binance", sink).expect("a reader thread");
    let refused = client.subscribe_quotes(Symbol::new("BTCUSDT")).expect_err("no session");
    assert!(matches!(refused, DataClientError::NotNow(_)), "{refused:?}");
}

/// **Each wire refusal keeps its class at the client's edge**: a full budget and a draining session are NOT NOW,
/// named by the refusing daemon; a not-now and a cap cross as themselves; a peer's own answer (a spelling, a venue's
/// refusal) stays its own; and an older daemon's `Subscribe` is classed by its words.
#[test]
fn every_wire_refusal_keeps_its_class_at_the_client_edge() {
    for kind in [
        StreamSubscriptionErrorKind::Budget {
            scope: crate::wire::StreamBudgetScope::SymbolsPerSession,
            held: 2,
            cap: 2,
        },
        StreamSubscriptionErrorKind::Draining,
        StreamSubscriptionErrorKind::NotNow("datahub: a join is in progress".into()),
    ] {
        let DataClientError::NotNow(text) = kind.into_live_error("datahub") else {
            panic!("not now")
        };
        assert!(text.text().starts_with("datahub"), "the refusing daemon is named: {text}");
    }
    let cap = StreamSubscriptionErrorKind::Cap("the pump cap is full".into());
    assert!(matches!(cap.into_live_error("gatewayhub"), DataClientError::Cap(_)));
    for kind in [
        StreamSubscriptionErrorKind::SymbolRejected("blank".to_string()),
        StreamSubscriptionErrorKind::Subscribe(
            "oanda EURUSD@7m: no OANDA candle granularity".into(),
        ),
    ] {
        let refused = kind.into_live_error("gatewayhub");
        assert!(
            matches!(refused, DataClientError::Subscribe(_)),
            "a peer's own answer: {refused:?}"
        );
    }
    let older = crate::legacy::as_older_kind(StreamSubscriptionErrorKind::Cap("full".into()));
    assert!(matches!(older.into_live_error("gatewayhub"), DataClientError::Cap(_)));
    // The daemon's half keeps the class the datahub forwards from its gatewayhub.
    for (live, wire) in [
        (DataClientError::NotNow("n".into()), StreamSubscriptionErrorKind::NotNow("n".into())),
        (DataClientError::Cap("c".into()), StreamSubscriptionErrorKind::Cap("c".into())),
    ] {
        assert_eq!(StreamSubscriptionErrorKind::from_live_error(&live), wire);
    }
}

// ---- a key's names are typed ONCE, when it is bound ----

/// A sink that notes which verb each tick came through: the typed one (its key) or the text one (its words).
#[derive(Default)]
struct VerbNotes(Mutex<Vec<String>>);

impl DataClientSink for VerbNotes {
    fn seed_bars(&self, _: SeriesKey, _: Vec<Bar>) {}
    fn close_bar(&self, _: SeriesKey, _: Bar) {}
    fn forming_bar(&self, _: SeriesKey, _: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _: f64, _: i64) {}
    fn quote(&self, key: InstrumentKey, q: TickQuote) {
        lock(&self.0).push(format!(
            "typed quote {} {} body={}",
            key.venue.word(),
            key.symbol,
            q.symbol
        ));
    }
    fn trade(&self, key: InstrumentKey, _: TickTrade) {
        lock(&self.0).push(format!("typed trade {} {}", key.venue.word(), key.symbol));
    }
    fn book(&self, key: InstrumentKey, _: Arc<vike_marketdata::L2Book>) {
        lock(&self.0).push(format!("typed book {} {}", key.venue.word(), key.symbol));
    }
}

fn noted(venue: &str, symbol: &str) -> (Rig, Arc<VerbNotes>) {
    let notes = Arc::new(VerbNotes::default());
    let rig = Rig::over_venue(
        venue,
        Box::new(NoDial),
        Arc::new(RecordingSink::default()),
        Arc::clone(&notes) as Arc<dyn DataClientSink>,
        vec![(1, quotes(symbol), Phase::Awaiting)],
    );
    (rig, notes)
}

fn quote_of(ts: i64, symbol: &str) -> TickQuote {
    TickQuote { symbol: symbol.into(), ..quote(ts) }
}

/// **A key's names are typed once, when it is bound, and every tick of it is handed on under them.** The
/// acknowledgement interns the subscription's name; the quote, the trade and the folded book of the key go on
/// under `(binance, BTCUSDT)`.
#[test]
fn a_bound_key_hands_every_tick_on_typed_under_its_bound_name() {
    let (mut rig, notes) = noted("binance", "BTCUSDT");
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 });
    assert_eq!(
        rig.state.keys.get(7).map(|key| key.symbol),
        Some(Symbol::new("BTCUSDT")),
        "interned at the bind"
    );
    rig.deliver(StreamDown::Quote { k: 7, sequence: 1, quote: quote_of(1, "BTCUSDT") });
    rig.deliver(StreamDown::Trade { k: 7, sequence: 1, trade: trade(2) });
    let book = Box::new(vike_marketdata::L2Book::new(0.5));
    rig.deliver(StreamDown::Book { k: 7, sequence: 1, book });
    assert_eq!(
        *lock(&notes.0),
        [
            "typed quote binance BTCUSDT body=BTCUSDT",
            "typed trade binance BTCUSDT",
            "typed book binance BTCUSDT"
        ]
    );
}

/// **A reconnect binds afresh, and the old session's key resolves to nothing.** The new session acknowledges the
/// replayed subscription under another key: its ticks go on under the same instrument, and a frame naming the
/// previous session's key is a stray (dropped and counted), never filed under any instrument.
#[test]
fn a_reconnect_rebinds_the_name_and_the_previous_sessions_key_resolves_to_nothing() {
    let (mut rig, notes) = noted("binance", "BTCUSDT");
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 });
    rig.state = Reader::default(); // a new session: key ids belong to the session
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 3 });
    rig.deliver(StreamDown::Quote { k: 3, sequence: 1, quote: quote_of(1, "BTCUSDT") });
    rig.deliver(StreamDown::Quote { k: 7, sequence: 2, quote: quote_of(2, "BTCUSDT") });
    assert_eq!(*lock(&notes.0), ["typed quote binance BTCUSDT body=BTCUSDT"]);
    assert_eq!(rig.state.unknown, 1, "the old key is a stray of the new session");
}

/// **A session whose venue word this build does not know hands no tick on**: a tick is named by its venue, so
/// such a session's subscribe verbs refuse (`DataClientStream::subscribe`), and a frame that reached it anyway
/// is dropped, never filed under a stand-in venue.
#[test]
fn a_session_of_a_venue_this_build_does_not_know_hands_no_tick_on() {
    let (mut rig, notes) = noted("no-such-venue", "BTCUSDT");
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 });
    rig.deliver(StreamDown::Quote { k: 7, sequence: 1, quote: quote_of(1, "BTCUSDT") });
    assert!(lock(&notes.0).is_empty());
}

/// **A body that names another symbol than its key's is never filed as the key's name, nor as the body's.**
/// The key routes the tick (it always did: the sink was handed the key's name), and the tick keeps the name its
/// body carries, in the keyed binary body and in the codec form alike (`crate::binary_ticks::decode_stream_down_bound`,
/// `crate::keyed`).
#[test]
fn a_body_spelling_another_symbol_keeps_its_own_name_under_the_keys_instrument() {
    let (mut rig, notes) = noted("binance", "BTCUSDT.P");
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 });
    let frame = StreamDown::Quote { k: 7, sequence: 1, quote: quote_of(1, "BTCUSDT") };
    let code = Some(Venue::Binance.code());
    let name = Symbol::new("BTCUSDT.P");
    for binary in [true, false] {
        let mut body = Vec::new();
        if binary {
            assert!(crate::binary_ticks::encode_keyed_tick_into(
                &mut body,
                &frame,
                u32::MAX,
                1,
                Some(name)
            ));
        } else {
            let mut marked = frame.clone();
            assert!(crate::keyed::mark(&mut marked, name));
            body = crate::frame::encode_capped(&marked, u32::MAX).expect("encode");
        }
        let decoded = crate::binary_ticks::decode_stream_down_bound(&body[4..], code, |k| {
            rig.state.binding(k)
        })
        .expect("decodes");
        rig.deliver(decoded);
    }
    assert_eq!(
        *lock(&notes.0),
        [
            "typed quote binance BTCUSDT.P body=BTCUSDT",
            "typed quote binance BTCUSDT.P body=BTCUSDT"
        ],
        "the same in the binary body and the codec form"
    );
}

// ---- keyed ticks: the number, never a guess ----

/// A keyed quote body of key `k` on venue code `code`, naming the key's own name.
fn keyed_body(k: u32, code: u8, symbol: &str) -> Vec<u8> {
    let frame = StreamDown::Quote { k, sequence: 1, quote: quote_of(1, symbol) };
    let mut body = Vec::new();
    let name = Some(Symbol::new(symbol));
    assert!(crate::binary_ticks::encode_keyed_tick_into(&mut body, &frame, u32::MAX, code, name));
    body.split_off(4)
}

/// **A keyed tick resolves to its key's name, and to nothing else, ever.** A key bound this session reads back
/// under its name; a key this session never bound, or a tick of another venue's code, is REFUSED (the session is
/// rebuilt), never guessed; a key the receiver retired is dropped, and its id cannot name another instrument:
/// the next subscription is acknowledged under another key.
#[test]
fn a_keyed_tick_never_resolves_to_another_instrument() {
    let (mut rig, notes) = noted("binance", "BTCUSDT");
    rig.deliver(StreamDown::SubscribeOk { sid: 1, k: 7 });
    let code = Some(Venue::Binance.code());
    let read = |rig: &Rig, body: &[u8]| {
        crate::binary_ticks::decode_stream_down_bound(body, code, |k| rig.state.binding(k))
    };
    let bound = read(&rig, &keyed_body(7, 1, "BTCUSDT")).expect("decodes");
    rig.deliver(bound);
    assert_eq!(*lock(&notes.0), ["typed quote binance BTCUSDT body=BTCUSDT"]);

    let stray = read(&rig, &keyed_body(8, 1, "ETHUSDT")).expect_err("a key never bound");
    assert_eq!(stray.kind(), io::ErrorKind::InvalidData);
    assert!(stray.to_string().contains("never bound"), "{stray}");
    let foreign = read(&rig, &keyed_body(7, Venue::Bybit.code(), "BTCUSDT")).expect_err("bybit's");
    assert!(foreign.to_string().contains("venue code"), "{foreign}");

    // Retired by an unsubscribe here: a tick still in flight is dropped, and no later key reuses the id.
    rig.state.keys.remove(7);
    rig.state.retired.push_back(7);
    let dropped = read(&rig, &keyed_body(7, 1, "BTCUSDT")).expect_err("retired");
    assert!(crate::binary_ticks::is_retired_key_tick(&dropped), "dropped, not a fault: {dropped}");
    assert_eq!(lock(&notes.0).len(), 1, "nothing more was delivered");
}
