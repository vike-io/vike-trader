//! `DataClientSinkStrategyLaneLink`'s decisions, with no socket: which `GapStart` is the link's, what closes it, what must pass
//! untouched. The behaviour over a real link (the engine's own loss disclosure, the replay, the dial and
//! the open) is `tests/strat_feed.rs`.

use std::sync::atomic::{AtomicBool, Ordering};

use vike_data::{RecordingSink, SinkCall};
use vike_marketdata::{L2BookUpdateKind, TickQuote, TickTrade};

use super::*;

/// The strategy link's word, as the recording sink keeps it.
fn link_word() -> String {
    StreamWord::StrategyLink.to_string()
}

struct Rig {
    rec: Arc<RecordingSink>,
    sink: Arc<DataClientSinkStrategyLaneLink>,
    down: Arc<AtomicBool>,
}

fn rig() -> Rig {
    let rec = Arc::new(RecordingSink::default());
    let sink = Arc::new(DataClientSinkStrategyLaneLink::new(rec.clone()));
    let down = Arc::new(AtomicBool::new(false));
    let d = Arc::clone(&down);
    sink.down.set(Box::new(move || d.load(Ordering::SeqCst))).ok();
    // The feed counts a symbol before it asks the engine for it: the two these tests drive are held.
    sink.hold("S");
    sink.hold("T");
    Rig { rec, sink, down }
}

fn gap(at: i64) -> StreamStatus {
    StreamStatus::GapStart { at_timestamp_ms: at }
}

fn live(at: Option<i64>) -> StreamStatus {
    StreamStatus::Live { gap_started_timestamp_ms: at }
}

fn bar() -> Bar {
    Bar::ohlcv(1, 1.0, 2.0, 0.5, 1.5, 3.0)
}

/// Fourteen verbs in, fourteen calls out, each the verb that went in: a verb added to `DataClientSink` with a
/// default body compiles in `DataClientSinkStrategyLaneLink` without being forwarded, and this list is where it is missed.
#[test]
fn every_sink_verb_is_forwarded() {
    let r = rig();
    let s = &r.sink;
    // A bar and a tick are named by a key, whose venue is a real one: `v` is no venue.
    let series = SeriesKey::from_words("binance", "S", "1m").expect("a series");
    let key = series.instrument;
    s.seed_bars(series, vec![bar()]);
    s.close_bar(series, bar());
    s.fill_bars(series, vec![bar(), bar()]);
    s.forming_bar(series, bar());
    s.mark_tick(key, 1.0, 2);
    s.bar_close_tick(key, 1.0, 2);
    s.l2_snapshot("v", "S", 0.5, vec![L2BookLevel { price: 1.0, qty: 1.0 }], vec![], 3);
    s.quote(
        key,
        TickQuote {
            timestamp: 1,
            local_timestamp: 0,
            bid: 1.0,
            ask: 2.0,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
    );
    s.trade(
        key,
        TickTrade {
            timestamp: 1,
            local_timestamp: 0,
            price: 1.5,
            size: 1.0,
            is_buyer_maker: false,
            symbol: Default::default(),
        },
    );
    s.book(key, Arc::new(L2Book::new(0.5)));
    s.book_update(
        key,
        L2BookUpdate {
            timestamp: 1,
            local_timestamp: 0,
            sequence: 1,
            kind: L2BookUpdateKind::Delta,
            tick_size: 0.5,
            bids: vec![],
            asks: vec![],
            symbol: vike_marketdata::Symbol::default(),
        },
    );
    s.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), live(None));
    s.data_delay("v", "S", StreamWord::Lane(StreamLabel::Quotes), StreamDelay::RealTime);
    s.funding(
        key,
        vike_marketdata::FundingRate {
            timestamp: 1,
            symbol: String::new(),
            rate: 0.0001,
            interval_ms: None,
            next_timestamp: Some(2),
            predicted: None,
            price: None,
        },
    );
    let calls = r.rec.recorded();
    assert_eq!(calls.len(), 14, "every verb reached the host's sink exactly once: {calls:?}");
    let kinds: Vec<&str> = calls
        .iter()
        .map(|c| match c {
            SinkCall::SeedBars { .. } => "seed_bars",
            SinkCall::CloseBar { .. } => "close_bar",
            SinkCall::FillBars { .. } => "fill_bars",
            SinkCall::FormingBar { .. } => "forming_bar",
            SinkCall::MarkTick { .. } => "mark_tick",
            SinkCall::BarCloseTick { .. } => "bar_close_tick",
            SinkCall::L2Snapshot { .. } => "l2_snapshot",
            SinkCall::Quote { .. } => "quote",
            SinkCall::Trade { .. } => "trade",
            SinkCall::Book { .. } => "book",
            SinkCall::BookUpdate { .. } => "book_update",
            SinkCall::StreamStatus { .. } => "stream_status",
            SinkCall::DataDelay { .. } => "data_delay",
            SinkCall::Funding { .. } => "funding",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "seed_bars",
            "close_bar",
            "fill_bars",
            "forming_bar",
            "mark_tick",
            "bar_close_tick",
            "l2_snapshot",
            "quote",
            "trade",
            "book",
            "book_update",
            "stream_status",
            "data_delay",
            "funding"
        ]
    );
}

/// A link loss reaches the host as ONE `GapStart` per held symbol under the strat-link word, carrying
/// the engine's stamp (when the gap opened), and never as the lane's own word: the venue's `Live` must
/// not be able to close it.
#[test]
fn a_link_loss_is_disclosed_once_per_symbol_under_the_strategy_link_word() {
    let r = rig();
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Trades), gap(90));
    r.sink.stream_status("v", "S", StreamWord::from_word("1m").expect("a stream word"), gap(95));
    r.sink.stream_status("v", "T", StreamWord::Lane(StreamLabel::Quotes), gap(120));
    assert_eq!(
        r.rec.stream_statuses_by_symbol(),
        vec![("S".into(), link_word(), gap(100)), ("T".into(), link_word(), gap(120))],
        "one disclosure per symbol, the first lane's stamp, no lane word"
    );
    assert_eq!(r.sink.open_gaps(), 2);
}

/// A status the peer FORWARDED (the session is open) is the venue's own disclosure and passes untouched
/// with its lane word, and so does the `Live` that answers it: nothing the link did is withheld.
#[test]
fn a_status_the_peer_forwarded_passes_unchanged() {
    let r = rig();
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), live(Some(100)));
    assert_eq!(
        r.rec.stream_statuses_by_symbol(),
        vec![
            ("S".into(), "quotes".into(), gap(100)),
            ("S".into(), "quotes".into(), live(Some(100)))
        ]
    );
    assert_eq!(r.sink.open_gaps(), 0);
}

/// A sink whose engine could not be probed (`down` unset) treats nothing as a link loss: the engine's
/// plain behaviour, never a guess.
#[test]
fn without_a_probe_nothing_is_a_link_loss() {
    let rec = Arc::new(RecordingSink::default());
    let sink = DataClientSinkStrategyLaneLink::new(rec.clone());
    sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    assert_eq!(rec.stream_statuses_by_symbol(), vec![("S".into(), "quotes".into(), gap(100))]);
    assert_eq!(sink.open_gaps(), 0);
}

/// The engine's `Live` for a re-acknowledged lane closes the symbol's strat-link gap with the stamp the
/// gap OPENED at, and the other lanes' `Live`s of that outage are withheld too.
#[test]
fn the_reacknowledgement_closes_the_gap_with_its_opening_stamp() {
    let r = rig();
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Trades), gap(90));
    r.down.store(false, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), live(Some(100)));
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Trades), live(Some(90)));
    assert_eq!(
        r.rec.stream_statuses_by_symbol(),
        vec![("S".into(), link_word(), gap(100)), ("S".into(), link_word(), live(Some(100)))],
        "one close, stamped when the gap opened; the lanes' own Lives are withheld"
    );
    assert_eq!(r.sink.open_gaps(), 0);
}

/// A venue `Live` the link did not withhold passes: eating one would close a venue-socket outage the
/// link never opened.
#[test]
fn a_venue_live_with_nothing_withheld_passes() {
    let r = rig();
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), live(Some(5)));
    assert_eq!(
        r.rec.stream_statuses_by_symbol(),
        vec![("S".into(), "quotes".into(), live(Some(5)))]
    );
}

/// `Stale` is never the link's: it passes with its lane word and opens no gap, down or up.
#[test]
fn stale_is_never_synthesized_or_withheld() {
    let r = rig();
    r.down.store(true, Ordering::SeqCst);
    let stale = StreamStatus::Stale { newest_data_timestamp_ms: 1, now_ms: 2 };
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), stale);
    assert_eq!(r.rec.stream_statuses_by_symbol(), vec![("S".into(), "quotes".into(), stale)]);
    assert_eq!(r.sink.open_gaps(), 0);
}

/// An unsubscribe of the symbol's LAST subscription during the outage closes the gap on the spot: the
/// engine drops it from its replay and says nothing, and the dead-man's window would otherwise stay open
/// until it tripped. The withheld `Live` of the pair is forgotten with it, so a later genuine one passes.
#[test]
fn giving_up_the_last_subscription_closes_the_gap_at_once() {
    let r = rig();
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    r.down.store(false, Ordering::SeqCst);
    r.sink.released("v", "S", StreamWord::Lane(StreamLabel::Quotes), false, false);
    assert_eq!(
        r.rec.stream_statuses_by_symbol(),
        vec![("S".into(), link_word(), gap(100)), ("S".into(), link_word(), live(Some(100)))]
    );
    assert_eq!(r.sink.open_gaps(), 0);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), live(Some(7)));
    assert_eq!(
        r.rec.stream_statuses_by_symbol().len(),
        3,
        "the venue's Live for the pair is no longer withheld"
    );
}

/// A symbol that still has another held subscription keeps its gap open (its replay will close it);
/// only the pair nobody holds is forgotten.
#[test]
fn giving_up_one_of_two_lanes_keeps_the_gap_open() {
    let r = rig();
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Trades), gap(100));
    r.down.store(false, Ordering::SeqCst);
    r.sink.released("v", "S", StreamWord::Lane(StreamLabel::Quotes), false, true);
    assert_eq!(
        r.rec.stream_statuses_by_symbol().len(),
        1,
        "no close while the symbol still has a lane"
    );
    assert_eq!(r.sink.open_gaps(), 1);
    // The surviving lane's re-acknowledgement closes it; the given-up lane's Live is no longer withheld.
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Trades), live(Some(100)));
    assert_eq!(
        r.rec.stream_statuses_by_symbol().last(),
        Some(&("S".into(), link_word(), live(Some(100))))
    );
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), live(Some(100)));
    assert_eq!(
        r.rec.stream_statuses_by_symbol().last(),
        Some(&("S".into(), "quotes".into(), live(Some(100))))
    );
}

#[test]
fn a_stated_heartbeat_is_clamped_into_the_lane_range() {
    assert_eq!(stated_heartbeat(0), STRATEGY_LANE_HEARTBEAT_MIN);
    assert_eq!(stated_heartbeat(1), STRATEGY_LANE_HEARTBEAT_MIN);
    assert_eq!(stated_heartbeat(5_000), Duration::from_secs(5));
    assert_eq!(stated_heartbeat(3_600_000), STRATEGY_LANE_HEARTBEAT_MAX);
}

/// The opener states this lane's numbers and never prints a key.
#[test]
fn the_opener_states_the_lane_numbers_and_redacts_its_keys() {
    let o = StreamOpenerStrategyLane::new(
        "127.0.0.1:17878",
        HubKeys::new(b"observe-secret".to_vec(), b"control-secret".to_vec())
            .with_trade(b"trade-secret".to_vec()),
        StrategyLaneTimings::default(),
    )
    .on_network(Some("testnet"));
    let limits = o.limits();
    assert_eq!(limits.up_frame_ceiling_bytes, STRATEGY_LANE_UP_FRAME_CEILING_BYTES);
    assert_eq!(limits.down_frame_ceiling_bytes, STRATEGY_LANE_FRAME_CEILING_BYTES);
    assert_eq!(limits.max_symbol_bytes, STRATEGY_LANE_MAX_SYMBOL_BYTES);
    assert_eq!(o.timings().stream_read_floor, STRATEGY_LANE_READ_FLOOR);
    assert_eq!(o.addr(), "127.0.0.1:17878");
    let shown = format!("{o:?}");
    assert!(shown.contains("testnet") && shown.contains("trade=set"), "{shown}");
    for secret in ["observe-secret", "control-secret", "trade-secret"] {
        assert!(!shown.contains(secret), "a key reached Debug: {shown}");
    }
    let words = |text: &str| o.failure_text(&std::io::Error::other(text.to_string()));
    assert_eq!(words("boom"), "datahub 127.0.0.1:17878: strategy lane: boom");
    // A refused key, shown with the address once and the door's one id.
    let denied = HubCallError::AccessDenied("datahub auth denied (Trade): no".into());
    assert_eq!(
        o.failure_text(&std::io::Error::from(denied)),
        "datahub 127.0.0.1:17878: strategy lane: error [hub.access.denied]: datahub auth denied (Trade): no"
    );
}

// ---- W10b: the gap-closure holes and the holed book lane ---------------------------------------------

/// **A sibling lane that came back cannot vouch for one the peer refused for good** (review finding 5):
/// the symbol's gap closes at the LAST owed lane's re-acknowledgement, so a pump that never answers keeps
/// the window open (the dead-man trips on a feed that is truly not streaming) and the owner giving that
/// lane up closes it.
#[test]
fn a_live_sibling_lane_cannot_mask_a_lane_that_never_came_back() {
    let r = rig();
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    r.sink.stream_status("v", "S", StreamWord::TickLink, gap(100));
    r.down.store(false, Ordering::SeqCst);
    // Quotes come back; the pump (refused for good on replay) does not.
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), live(Some(100)));
    assert_eq!(
        r.rec.stream_statuses_by_symbol().len(),
        1,
        "no close while the pump is owed: {:?}",
        r.rec.stream_statuses_by_symbol()
    );
    assert_eq!(r.sink.open_gaps(), 1, "the window stays open, for the dead-man to act on");
    // The owner gives the dead pump up while quotes are still served: nothing is owed any more.
    r.sink.released("v", "S", StreamWord::TickLink, false, true);
    assert_eq!(
        r.rec.stream_statuses_by_symbol().last(),
        Some(&("S".into(), link_word(), live(Some(100)))),
        "the last owed lane is gone, so the gap closes"
    );
    assert_eq!(r.sink.open_gaps(), 0);
}

/// **An unsubscribe racing a link loss leaves no window nobody closes** (review finding 4): the engine's
/// `GapStart` list is computed before the unsubscribe, and delivered after the feed released the symbol.
/// A symbol the feed no longer holds is not disclosed, so no gap opens that no replay `Live` could close.
#[test]
fn a_link_loss_for_a_symbol_the_feed_no_longer_holds_is_not_disclosed() {
    let r = rig();
    // The unsubscribe returned (the symbol's last subscription): the feed gave it back.
    r.sink.released("v", "S", StreamWord::Lane(StreamLabel::Quotes), false, false);
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    assert!(
        r.rec.stream_statuses_by_symbol().is_empty(),
        "{:?}",
        r.rec.stream_statuses_by_symbol()
    );
    assert_eq!(r.sink.open_gaps(), 0, "no window was opened for a symbol nobody holds");
    // A symbol that IS held is disclosed as ever, and a refused subscribe gives its count back.
    r.sink.stream_status("v", "T", StreamWord::Lane(StreamLabel::Quotes), gap(110));
    assert_eq!(r.rec.stream_statuses_by_symbol().len(), 1);
    r.sink.hold("U");
    r.sink.hold_failed("U");
    r.sink.stream_status("v", "U", StreamWord::Lane(StreamLabel::Quotes), gap(120));
    assert_eq!(r.rec.stream_statuses_by_symbol().len(), 1, "a subscribe that failed held nothing");
}

/// **A feed being torn down closes its open gaps** (W6 DOUBT 3, review finding 5): a hot reload or a
/// disarm leaves no lane to be in doubt about, and the window would otherwise stay open until it tripped.
/// Idempotent, and a `GapStart` the engine still delivers afterwards opens nothing.
#[test]
fn closing_a_feed_closes_every_open_gap_once_and_forgets_what_it_held() {
    let r = rig();
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(100));
    r.sink.stream_status("v", "T", StreamWord::Lane(StreamLabel::Quotes), gap(120));
    assert_eq!(r.sink.open_gaps(), 2);
    r.sink.close_all("v");
    let closes: Vec<_> = r
        .rec
        .stream_statuses_by_symbol()
        .into_iter()
        .filter(|(_, w, s)| *w == link_word() && matches!(s, StreamStatus::Live { .. }))
        .collect();
    assert_eq!(
        closes,
        vec![
            ("S".into(), link_word(), live(Some(100))),
            ("T".into(), link_word(), live(Some(120)))
        ]
    );
    assert_eq!(r.sink.open_gaps(), 0);
    r.sink.close_all("v");
    assert_eq!(r.rec.stream_statuses_by_symbol().len(), 4, "the second close says nothing");
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Quotes), gap(130));
    assert_eq!(
        r.rec.stream_statuses_by_symbol().len(),
        4,
        "a late GapStart for a closed feed opens nothing"
    );
}

fn delta(seq: u64) -> L2BookUpdate {
    L2BookUpdate {
        timestamp: 1,
        local_timestamp: 0,
        sequence: seq,
        kind: L2BookUpdateKind::Delta,
        tick_size: 0.5,
        bids: vec![],
        asks: vec![],
        symbol: vike_marketdata::Symbol::default(),
    }
}

fn snapshot(seq: u64) -> L2BookUpdate {
    L2BookUpdate { kind: L2BookUpdateKind::Snapshot, ..delta(seq) }
}

fn book_kinds(rec: &RecordingSink) -> Vec<(u64, L2BookUpdateKind)> {
    rec.recorded()
        .into_iter()
        .filter_map(|c| match c {
            SinkCall::BookUpdate { update, .. } => Some((update.sequence, update.kind)),
            _ => None,
        })
        .collect()
}

/// **A holed book lane waits for its anchor** (review finding 3a): after a hole the engine disclosed under
/// the book word, deltas are withheld and counted (a delta applied past a hole corrupts the book silently),
/// an anchor passes and re-bases the lane, and the flag a consumer polls follows. The link's own loss
/// under the book word is NOT a hole: the replay brings a fresh anchor.
#[test]
fn a_holed_book_lane_withholds_deltas_until_the_next_anchor() {
    let r = rig();
    let (s_key, t_key) = (
        InstrumentKey::new(vike_model::Venue::Binance, "S"),
        InstrumentKey::new(vike_model::Venue::Binance, "T"),
    );
    r.sink.book_update(s_key, delta(1));
    assert!(!r.sink.book_stale("S"));
    // The engine's hole disclosure: a GapStart/Live pair under the book word while the session is up.
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Book), gap(100));
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Book), live(Some(100)));
    assert!(r.sink.book_stale("S"), "the lane is stale from the hole");
    assert!(!r.sink.book_stale("T"), "another symbol's lane is untouched");
    r.sink.book_update(s_key, delta(2));
    r.sink.book_update(s_key, delta(3));
    assert_eq!(r.sink.book_deltas_withheld(), 2);
    r.sink.book_update(t_key, delta(1));
    r.sink.book_update(s_key, snapshot(4));
    assert!(!r.sink.book_stale("S"), "an anchor re-bases the lane");
    r.sink.book_update(s_key, delta(5));
    assert_eq!(
        book_kinds(&r.rec),
        vec![
            (1, L2BookUpdateKind::Delta),
            (1, L2BookUpdateKind::Delta),
            (4, L2BookUpdateKind::Snapshot),
            (5, L2BookUpdateKind::Delta)
        ],
        "the deltas between the hole and the anchor never reached the consumer"
    );
    assert_eq!(
        r.rec.stream_statuses_by_symbol().len(),
        2,
        "the disclosure itself passes untouched"
    );
    // A whole folded book re-anchors too.
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Book), gap(200));
    assert!(r.sink.book_stale("S"));
    r.sink.book(s_key, Arc::new(L2Book::new(0.5)));
    assert!(!r.sink.book_stale("S"));
    // The LINK's loss under the book word is not a hole.
    r.down.store(true, Ordering::SeqCst);
    r.sink.stream_status("v", "S", StreamWord::Lane(StreamLabel::Book), gap(300));
    assert!(!r.sink.book_stale("S"), "the replay anchors a fresh book");
}

// ---- a count series re-folded by a restarted datahub (the module doc's section) ----

/// A `4t` series of "S" (decision 0315): its bars are named by their opens below.
fn count_series() -> SeriesKey {
    SeriesKey::from_words("binance", "S", "4t").expect("a count series")
}

fn count_bar(open: i64) -> Bar {
    Bar::ohlcv(open, 101.0, 110.0, 96.0, 108.0, 4.0)
}

fn trade_at(timestamp: i64) -> TickTrade {
    TickTrade {
        timestamp,
        local_timestamp: 0,
        price: 100.0,
        size: 1.0,
        is_buyer_maker: false,
        symbol: Default::default(),
    }
}

/// The opens the consumer was handed, a seed's bars together, in order (`RecordingSink` takes a count seed and a
/// count close by the trait's defaults, as `seed_bars` and `close_bar`).
fn handed_opens(rec: &RecordingSink) -> Vec<Vec<i64>> {
    rec.recorded()
        .into_iter()
        .filter_map(|c| match c {
            SinkCall::SeedBars { bars, .. } => Some(bars.iter().map(|b| b.timestamp).collect()),
            SinkCall::CloseBar { bar, .. } => Some(vec![bar.timestamp]),
            _ => None,
        })
        .collect()
}

/// **The same bar closed again by a restarted datahub is not handed on twice.** Bar K (open 1 000, close 1 300) was
/// handed on; the datahub died before its writer flushed K's trades, so the new process's seed ends at K−1, and the
/// feed's warm-up brings K's trades back after the cut, so K closes again. Handed on, the consumer would replace its
/// history with the short seed and fold K a second time (its arms judged and its strategies stepped on K's trades
/// twice). The short seed and the second K are withheld; the next bar passes.
#[test]
fn a_bar_a_restarted_datahub_closes_again_is_not_handed_on_twice() {
    let r = rig();
    let (s, key) = (&r.sink, count_series());
    s.seed_count_bars(key, vec![count_bar(600)], vec![900]);
    s.close_count_bar(key, count_bar(1_000), 1_300);
    // The datahub restarts: its store lacks K's trades.
    s.seed_count_bars(key, vec![count_bar(600)], vec![900]);
    s.close_count_bar(key, count_bar(1_000), 1_300);
    s.close_count_bar(key, count_bar(6_000), 6_400);
    assert_eq!(
        handed_opens(&r.rec),
        [vec![600], vec![1_000], vec![6_000]],
        "the consumer is handed K once, and nothing that would shorten its history"
    );
}

/// **A bar cut over trades the consumer folded is not handed on.** A trade of bar K lost for good moves every later
/// edge by one: the new fold's K′ opens at K's open and closes one trade later, at 6 000. It repeats K's trades, so
/// it is withheld; K+1′ opens after K's close and passes.
#[test]
fn a_bar_re_cut_over_folded_trades_is_not_handed_on() {
    let r = rig();
    let (s, key) = (&r.sink, count_series());
    s.seed_count_bars(key, vec![count_bar(600)], vec![900]);
    s.close_count_bar(key, count_bar(1_000), 1_300);
    s.seed_count_bars(key, vec![count_bar(600)], vec![900]);
    s.close_count_bar(key, count_bar(1_000), 6_000);
    s.close_count_bar(key, count_bar(6_100), 6_400);
    assert_eq!(handed_opens(&r.rec), [vec![600], vec![1_000], vec![6_100]]);
}

/// **What advances passes as before**: a burst's bar that opens in the last close's millisecond, and a seed that
/// reaches the last close (a reconnect to a datahub that kept running seeds from the bars it kept).
#[test]
fn a_burst_and_a_seed_that_reaches_the_last_close_are_handed_on() {
    let r = rig();
    let (s, key) = (&r.sink, count_series());
    s.close_count_bar(key, count_bar(1_000), 1_300);
    s.close_count_bar(key, count_bar(1_300), 1_300);
    s.seed_count_bars(key, vec![count_bar(1_000), count_bar(1_300)], vec![1_300, 1_300]);
    s.close_count_bar(key, count_bar(1_300), 1_350);
    assert_eq!(handed_opens(&r.rec), [vec![1_000], vec![1_300], vec![1_000, 1_300], vec![1_300]]);
}

/// **A counted pair's trade older than one handed on is not handed on again** (the fold hands the pair's trades
/// too, decision 0315 point 8, and a restarted datahub's warm-up hands them a second time). Before any count series
/// every trade passes as it comes; a trade in the newest millisecond passes (a burst); another pair's trades are
/// untouched.
#[test]
fn a_counted_pairs_trade_older_than_one_handed_on_is_not_handed_again() {
    let r = rig();
    let (s, key) = (&r.sink, count_series());
    let (pair, other) = (key.instrument, InstrumentKey::new(vike_model::Venue::Binance, "T"));
    for ts in [1_300, 1_100] {
        s.trade(pair, trade_at(ts));
    }
    s.seed_count_bars(key, vec![count_bar(600)], vec![900]);
    for ts in [1_200, 1_300, 1_300] {
        s.trade(pair, trade_at(ts));
    }
    // The restarted datahub's warm-up hands 1 200 and 1 300 again, then a new trade.
    for ts in [1_200, 1_300, 1_350] {
        s.trade(pair, trade_at(ts));
    }
    for ts in [1_300, 1_200] {
        s.trade(other, trade_at(ts));
    }
    let heard: Vec<(String, i64)> =
        r.rec.trades().into_iter().map(|(_, symbol, t)| (symbol, t.timestamp)).collect();
    let want: Vec<(String, i64)> = [
        ("S", 1_300),
        ("S", 1_100),
        ("S", 1_200),
        ("S", 1_300),
        ("S", 1_300),
        ("S", 1_300),
        ("S", 1_350),
        ("T", 1_300),
        ("T", 1_200),
    ]
    .into_iter()
    .map(|(symbol, ts)| (symbol.to_string(), ts))
    .collect();
    assert_eq!(
        heard, want,
        "the warm-up's 1 200 is withheld; its 1 300 is in the newest millisecond"
    );
}

/// **A pair whose last count series is given up has its trades handed on as they come again**, and a link that
/// counts nothing takes no lock per trade.
#[test]
fn a_pair_no_count_series_holds_has_every_trade_handed_on() {
    let r = rig();
    let (s, key) = (&r.sink, count_series());
    s.seed_count_bars(key, vec![count_bar(600)], vec![900]);
    s.trade(key.instrument, trade_at(1_300));
    s.uncounted("S");
    s.trade(key.instrument, trade_at(1_200));
    assert_eq!(r.rec.trades().len(), 2, "nothing counts the pair: an older trade is no repeat");
    assert!(!s.counting.load(Ordering::Relaxed));
}
