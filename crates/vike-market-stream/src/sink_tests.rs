use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::queue::StreamQueueItem;
use crate::queue::queue_tests::depth_sequences;
use vike_model::Venue;

fn limits(bytes: usize, frames: usize) -> StreamSinkLimits {
    StreamSinkLimits {
        queue: StreamQueueLimits { bytes, frames, control_frames: 64 },
        max_keys: 8,
        max_unsolicited: 2,
    }
}

fn big() -> StreamSinkLimits {
    limits(1 << 22, 1 << 15)
}

fn tick(ts: i64) -> TickQuote {
    vike_marketdata::test_support::quote(ts, 1.0, 2.0)
}

fn bar(ts: i64) -> Bar {
    vike_marketdata::test_support::distinct_ohlc_bar(ts, 3.0)
}

/// Everything the writer would write, in order, until it goes idle.
fn drain(sink: &DataClientSinkStream) -> Vec<StreamDown> {
    let mut out = Vec::new();
    loop {
        match sink.next(Duration::from_millis(1)) {
            StreamSinkNext::Frame(taken) => {
                out.extend(taken.gaps);
                out.push(taken.item.into_frame());
            }
            StreamSinkNext::Gaps(gaps) => out.extend(gaps),
            StreamSinkNext::Heartbeat => out.push(StreamDown::Heartbeat),
            StreamSinkNext::End(reason) => {
                if let Some(r) = reason {
                    out.push(StreamDown::Bye(r));
                }
                return out;
            }
            StreamSinkNext::Idle => return out,
        }
    }
}

/// The reader's guard ends the session when it drops, and only then; silently (no `Bye`), because
/// the reader that held it is gone.
#[test]
fn the_end_on_drop_guard_ends_the_session_when_it_drops() {
    let sink = DataClientSinkStream::new("binance", big());
    {
        let _end = sink.end_on_drop();
        assert!(!sink.is_ended(), "ended while the reader still held the guard");
    }
    assert!(sink.is_ended(), "the guard dropped and the session lives on");
    assert!(
        drain(&sink).iter().all(|f| !matches!(f, StreamDown::Bye(_))),
        "a silent end wrote a Bye"
    );
}

#[test]
fn a_seed_emitted_inside_subscribe_is_delivered_after_its_sub_ok() {
    let sink = DataClientSinkStream::new("binance", big());
    let opened = sink.open_sub("BTCUSDT").expect("open");
    assert_eq!(opened.kind, StreamSinkOpenKind::Fresh);
    // The venue client emits from INSIDE subscribe_bars, before it returns...
    let series = SeriesKey::from_words("binance", "BTCUSDT", "1m").expect("a series");
    sink.seed_bars(series, vec![bar(0)]);
    sink.stream_status(
        "binance",
        "BTCUSDT",
        StreamWord::from_word("1m").expect("a stream word"),
        StreamStatus::Live { gap_started_timestamp_ms: None },
    );
    // ...so nothing may be delivered yet.
    assert!(drain(&sink).is_empty(), "a frame of a key reached the writer before its SubscribeOk");
    sink.sub_ok(7, "BTCUSDT", opened);
    let frames = drain(&sink);
    match frames.as_slice() {
        [
            StreamDown::SubscribeOk { sid: 7, k },
            StreamDown::Seed { k: sk, sequence: 1, .. },
            StreamDown::Status { k: stk, .. },
        ] => {
            assert_eq!((k, sk, stk), (&opened.k, &opened.k, &opened.k));
        }
        other => panic!("{other:?}"),
    }
}

/// **A tick lands under the key its subscription bound**, in emission order, and a tick of a symbol nobody asked
/// for binds its key by a `Key` frame.
#[test]
fn a_tick_lands_under_the_key_its_subscription_bound() {
    let sink = DataClientSinkStream::new("binance", big());
    sink.carry_funding();
    let opened = sink.open_sub("BTCUSDT").expect("open");
    sink.sub_ok(1, "BTCUSDT", opened);
    let key = InstrumentKey::new(Venue::Binance, "BTCUSDT");
    sink.quote(key, tick(1));
    sink.trade(key, vike_marketdata::test_support::trade(2, 1.5, 1.0, false));
    sink.mark_tick(key, 1.5, 3);
    let funding = FundingRate {
        timestamp: 3,
        symbol: String::new(),
        rate: 0.0001,
        interval_ms: None,
        next_timestamp: None,
        predicted: None,
        price: None,
    };
    sink.funding(key, funding);
    sink.quote(InstrumentKey::new(Venue::Binance, "ETHUSDT"), tick(4));
    match drain(&sink).as_slice() {
        [
            StreamDown::SubscribeOk { sid: 1, k },
            StreamDown::Quote { k: qk, sequence: 1, .. },
            StreamDown::Trade { k: tk, sequence: 1, .. },
            StreamDown::Mark { k: mk, .. },
            StreamDown::Funding { k: fk, .. },
            StreamDown::Key { k: eth, symbol },
            StreamDown::Quote { k: ek, sequence: 1, .. },
        ] => {
            assert_eq!([qk, tk, mk, fk], [k; 4]);
            assert_eq!((eth, symbol.as_str()), (ek, "ETHUSDT"));
            assert_ne!(eth, k);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_refused_subscription_forgets_its_key_and_its_frames() {
    let sink = DataClientSinkStream::new("binance", big());
    let opened = sink.open_sub("BTCUSDT").expect("open");
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), tick(0));
    sink.sub_failed(3, "BTCUSDT", opened, StreamSubscriptionErrorKind::Subscribe("no".into()));
    let frames = drain(&sink);
    assert!(
        matches!(frames.as_slice(), [StreamDown::SubscribeError { sid: 3, .. }]),
        "a refused key's frames reached the wire: {frames:?}"
    );
    // The symbol is free to bind again, under a NEW key (a key is never reused in a session).
    let again = sink.open_sub("BTCUSDT").expect("open again");
    assert_eq!(again.kind, StreamSinkOpenKind::Fresh);
    assert_ne!(again.k, opened.k);
}

#[test]
fn a_second_subscription_on_a_symbol_shares_its_key() {
    let sink = DataClientSinkStream::new("binance", big());
    let first = sink.open_sub("ETHUSDT").expect("open");
    sink.sub_ok(1, "ETHUSDT", first);
    let second = sink.open_sub("ETHUSDT").expect("open");
    assert_eq!((second.k, second.kind), (first.k, StreamSinkOpenKind::Existing));
    sink.sub_ok(2, "ETHUSDT", second);
    let frames = drain(&sink);
    assert!(matches!(
        frames.as_slice(),
        [StreamDown::SubscribeOk { sid: 1, .. }, StreamDown::SubscribeOk { sid: 2, .. }]
    ));
}

#[test]
fn a_symbol_nobody_asked_for_is_announced_by_a_key_frame_before_its_first_frame() {
    let sink = DataClientSinkStream::new("polymarket", big());
    sink.quote(InstrumentKey::new(Venue::Polymarket, "TOKEN-A"), tick(0));
    sink.quote(InstrumentKey::new(Venue::Polymarket, "TOKEN-A"), tick(1));
    let frames = drain(&sink);
    match frames.as_slice() {
        [
            StreamDown::Key { k, symbol },
            StreamDown::Quote { k: qk, sequence: 1, .. },
            StreamDown::Quote { sequence: 2, .. },
        ] => {
            assert_eq!(symbol, "TOKEN-A");
            assert_eq!(k, qk);
        }
        other => panic!("{other:?}"),
    }
    // A later subscription to it adopts the key rather than minting another.
    let opened = sink.open_sub("TOKEN-A").expect("open");
    assert_eq!(opened.kind, StreamSinkOpenKind::Adopted);
}

#[test]
fn unasked_symbols_past_the_cap_are_dropped_and_counted_not_bound() {
    let sink = DataClientSinkStream::new("polymarket", big()); // max_unsolicited = 2
    for symbol in ["A", "B", "C", "D"] {
        sink.quote(InstrumentKey::new(Venue::Polymarket, symbol), tick(0));
    }
    let frames = drain(&sink);
    let keys = frames.iter().filter(|f| matches!(f, StreamDown::Key { .. })).count();
    assert_eq!(keys, 2);
    assert_eq!(sink.summary().unbound_dropped, 2, "the dropped frames were not counted");
}

#[test]
fn the_symbol_cap_is_a_transient_budget_refusal() {
    let sink = DataClientSinkStream::new("binance", limits(1 << 20, 1000)); // max_keys = 8
    for i in 0..8 {
        sink.open_sub(&format!("S{i}")).expect("under the cap");
    }
    match sink.open_sub("S8") {
        Err(StreamSubscriptionErrorKind::Budget { held: 8, cap: 8, .. }) => {}
        other => panic!("{other:?}"),
    }
}

/// **A refusal's class goes only to a subscriber that reads it** (decision 0112, owner's Q8): a session whose
/// connection said it reads the refusal frame is sent `NotNow` and `Cap` as themselves; any other is sent the
/// `Subscribe` an older subscriber classes by its words, so any deploy order keeps the tradehub's choice right.
#[test]
fn a_refusal_class_goes_only_to_a_subscriber_that_reads_it() {
    let refusals = |sink: &DataClientSinkStream| {
        sink.refuse(1, StreamSubscriptionErrorKind::Cap("the pump cap is full".into()));
        sink.refuse(2, StreamSubscriptionErrorKind::NotNow("a join is in progress".into()));
        drain(sink)
            .into_iter()
            .filter_map(|f| match f {
                StreamDown::SubscribeError { err, .. } => Some(err),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let older = DataClientSinkStream::new("binance", big());
    let sent = refusals(&older);
    assert!(
        sent.iter().all(|k| matches!(k, StreamSubscriptionErrorKind::Subscribe(_)))
            && sent.len() == 2,
        "{sent:?}"
    );
    assert!(matches!(
        sent[0].clone().into_live_error("gatewayhub"),
        vike_data::DataClientError::Cap(_)
    ));
    assert!(matches!(
        sent[1].clone().into_live_error("gatewayhub"),
        vike_data::DataClientError::NotNow(_)
    ));

    let reader = DataClientSinkStream::new("binance", big());
    reader.carry_refusal_kinds();
    assert_eq!(
        refusals(&reader),
        vec![
            StreamSubscriptionErrorKind::Cap("the pump cap is full".into()),
            StreamSubscriptionErrorKind::NotNow("a join is in progress".into()),
        ]
    );
}

#[test]
fn the_last_unsubscribe_releases_the_key() {
    let sink = DataClientSinkStream::new("binance", big());
    let a = sink.open_sub("X").expect("open");
    sink.sub_ok(1, "X", a);
    let b = sink.open_sub("X").expect("open");
    sink.sub_ok(2, "X", b);
    drain(&sink);
    sink.sub_ended("X");
    // One subscription remains: still bound.
    assert_eq!(sink.open_sub("X").expect("still bound").kind, StreamSinkOpenKind::Existing);
    sink.sub_ended("X");
    sink.sub_ended("X");
    // None remain: a new binding is a fresh key.
    let fresh = sink.open_sub("X").expect("rebind");
    assert_eq!(fresh.kind, StreamSinkOpenKind::Fresh);
    assert_ne!(fresh.k, a.k);
}

#[test]
fn finish_ends_the_writer_with_the_reason_and_later_pushes_are_ignored() {
    let sink = DataClientSinkStream::new("binance", big());
    sink.quote(InstrumentKey::new(Venue::Binance, "A"), tick(0));
    sink.finish(Some(StreamByeReason::ServerStopping));
    sink.finish(Some(StreamByeReason::ClientClosed)); // the first reason stands
    assert!(sink.is_ended());
    sink.quote(InstrumentKey::new(Venue::Binance, "A"), tick(1));
    let frames = drain(&sink);
    assert!(
        matches!(frames.as_slice(), [StreamDown::Bye(StreamByeReason::ServerStopping)]),
        "{frames:?}"
    );
    assert!(matches!(sink.open_sub("B"), Err(StreamSubscriptionErrorKind::Draining)));
}

#[test]
fn a_ping_asks_for_a_heartbeat_once() {
    let sink = DataClientSinkStream::new("binance", big());
    sink.request_heartbeat();
    sink.request_heartbeat();
    let frames = drain(&sink);
    assert!(matches!(frames.as_slice(), [StreamDown::Heartbeat]), "{frames:?}");
}

#[test]
fn a_full_control_lane_ends_the_session_with_the_named_reason() {
    let mut l = big();
    l.queue.control_frames = 3;
    l.max_unsolicited = 100;
    let sink = DataClientSinkStream::new("binance", l);
    for i in 0..10 {
        sink.stream_status(
            "binance",
            &format!("S{i}"),
            StreamWord::from_word("1m").expect("a stream word"),
            StreamStatus::GapStart { at_timestamp_ms: i },
        );
    }
    assert!(sink.is_ended());
    let frames = drain(&sink);
    assert!(
        matches!(frames.last(), Some(StreamDown::Bye(StreamByeReason::ControlLaneOverflow))),
        "{frames:?}"
    );
}

/// **Never blocks the producer (the R3 property, at the sink).** A writer that never runs is a
/// consumer parked forever: the producer's calls must all return, the queue must stay inside its
/// bounds, and what was lost must be announced.
#[test]
fn a_parked_consumer_never_blocks_the_producer_and_the_bounds_hold() {
    let sink = DataClientSinkStream::new("binance", limits(64 * 1024, 512));
    let started = Instant::now();
    let mut worst = Duration::ZERO;
    for ts in 0..50_000 {
        let t0 = Instant::now();
        sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), tick(ts));
        worst = worst.max(t0.elapsed());
    }
    let total = started.elapsed();
    let (frames, bytes) = sink.queued();
    assert!(
        frames <= 512 && bytes <= 64 * 1024,
        "the bounds were exceeded: {frames} frames / {bytes} bytes"
    );
    assert!(
        total < Duration::from_secs(5),
        "50k pushes took {total:?}: the producer is being blocked"
    );
    assert!(worst < Duration::from_millis(250), "one push took {worst:?}");
    // Un-park: everything pushed is accounted for.
    let out = drain(&sink);
    let delivered = out.iter().filter(|f| matches!(f, StreamDown::Quote { .. })).count() as u64;
    let lost: u64 = out
        .iter()
        .map(|f| match f {
            StreamDown::Gap { dropped, .. } => *dropped,
            _ => 0,
        })
        .sum();
    assert_eq!(
        delivered + lost,
        50_000,
        "{delivered} delivered + {lost} disclosed != 50000 pushed"
    );
    assert!(lost > 0, "the test never overflowed");
}

/// Many producers and one consumer that is deliberately slow: whatever interleaving the scheduler
/// picks, each key's delivered frames and disclosed holes add up to what it pushed, its delivered
/// `seq`s only rise, and a hole is always announced before the frame after it.
#[test]
fn concurrent_producers_and_a_slow_consumer_lose_nothing_silently() {
    const PRODUCERS: usize = 4;
    const PER: i64 = 4_000;
    let mut l = limits(24 * 1024, 64);
    l.max_unsolicited = PRODUCERS;
    let sink = DataClientSinkStream::new("binance", l);
    let done = Arc::new(AtomicBool::new(false));

    let consumer = {
        let sink = sink.clone();
        let done = Arc::clone(&done);
        std::thread::Builder::new()
            .name("sink-test-wr".into())
            .spawn(move || {
                let mut out: Vec<StreamDown> = Vec::new();
                loop {
                    match sink.next(Duration::from_millis(5)) {
                        StreamSinkNext::Frame(t) => {
                            out.extend(t.gaps);
                            out.push(t.item.into_frame());
                            if out.len().is_multiple_of(16) {
                                std::thread::sleep(Duration::from_micros(200));
                            }
                        }
                        StreamSinkNext::Gaps(g) => out.extend(g),
                        StreamSinkNext::Idle if done.load(Ordering::SeqCst) => return out,
                        StreamSinkNext::Idle | StreamSinkNext::Heartbeat => {}
                        StreamSinkNext::End(_) => return out,
                    }
                }
            })
            .expect("spawn consumer")
    };
    let producers: Vec<_> = (0..PRODUCERS)
        .map(|p| {
            let sink = sink.clone();
            std::thread::Builder::new()
                .name(format!("sink-test-p{p}"))
                .spawn(move || {
                    let symbol = format!("SYM{p}");
                    for ts in 0..PER {
                        sink.quote(InstrumentKey::new(Venue::Binance, &symbol), tick(ts));
                    }
                })
                .expect("spawn producer")
        })
        .collect();
    for p in producers {
        p.join().expect("producer");
    }
    done.store(true, Ordering::SeqCst);
    let out = consumer.join().expect("consumer");

    // Resolve key -> symbol from the Key frames, then audit each key.
    let mut symbols: HashMap<u32, String> = HashMap::new();
    for f in &out {
        if let StreamDown::Key { k, symbol } = f {
            symbols.insert(*k, symbol.clone());
        }
    }
    assert_eq!(symbols.len(), PRODUCERS, "every producer's symbol is bound once");
    for (k, symbol) in &symbols {
        let mut last = 0u64;
        let mut delivered = 0u64;
        let mut lost = 0u64;
        let mut pending_gap_to: Option<u64> = None;
        for f in &out {
            match f {
                StreamDown::Quote { k: fk, sequence: seq, .. } if fk == k => {
                    assert!(*seq > last, "{symbol}: seq {seq} after {last}");
                    match pending_gap_to.take() {
                        Some(to) => assert_eq!(
                            *seq, to,
                            "{symbol}: the gap promised {to}, the frame is {seq}"
                        ),
                        None => assert_eq!(*seq, last + 1, "{symbol}: a silent hole before {seq}"),
                    }
                    last = *seq;
                    delivered += 1;
                }
                StreamDown::Gap {
                    k: gk,
                    dropped,
                    from_sequence: from_seq,
                    to_sequence: to_seq,
                    ..
                } if gk == k => {
                    assert_eq!(
                        *from_seq, last,
                        "{symbol}: a gap that does not start where delivery stopped"
                    );
                    assert!(to_seq > from_seq);
                    lost += dropped;
                    pending_gap_to = Some(*to_seq);
                }
                _ => {}
            }
        }
        // A tail gap names the number the NEXT frame would carry; every other gap was followed by it.
        let total = u64::try_from(PER).expect("fits");
        assert_eq!(
            delivered + lost,
            total,
            "{symbol}: {delivered} delivered + {lost} disclosed != {total}"
        );
    }
}

// ---- The class of a subscription ---------------------------------------------------------------------------

fn depth_in(sink: &DataClientSinkStream, ts: i64) {
    sink.l2_snapshot(
        "binance",
        "BTCUSDT",
        0.5,
        vec![L2BookLevel::new(100.0, 1.0)],
        vec![L2BookLevel::new(100.5, 1.0)],
        ts,
    );
}

#[test]
fn a_floor_set_before_the_venue_is_asked_covers_a_frame_emitted_inside_subscribe() {
    let sink = DataClientSinkStream::new("binance", big());
    let opened = sink.open_sub("BTCUSDT").expect("open");
    // The class goes in BEFORE `subscribe_depth` is called...
    assert_eq!(
        sink.set_delivery(opened.k, StreamLabel::Depth, DataClientSinkDelivery::Lossless),
        DataClientSinkDelivery::Conflatable,
        "the previous floor"
    );
    // ...so two snapshots the venue emits from inside it are both kept.
    depth_in(&sink, 1);
    depth_in(&sink, 2);
    sink.sub_ok(1, "BTCUSDT", opened);
    let frames = drain(&sink);
    match frames.as_slice() {
        [
            StreamDown::SubscribeOk { sid: 1, .. },
            StreamDown::Delivery {
                lane: StreamLabel::Depth,
                class: DataClientSinkDelivery::Lossless,
                ..
            },
            StreamDown::Depth { sequence: 1, .. },
            StreamDown::Depth { sequence: 2, .. },
        ] => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(sink.summary().queue.superseded, 0);
}

#[test]
fn a_change_of_class_is_announced_in_frame_order_and_a_no_op_says_nothing() {
    let sink = DataClientSinkStream::new("binance", big());
    let opened = sink.open_sub("BTCUSDT").expect("open");
    sink.sub_ok(1, "BTCUSDT", opened);
    assert!(drain(&sink).len() == 1, "just the SubscribeOk");

    depth_in(&sink, 1);
    depth_in(&sink, 2); // supersedes 1: conflatable
    assert_eq!(
        sink.set_delivery(opened.k, StreamLabel::Depth, DataClientSinkDelivery::Lossless),
        DataClientSinkDelivery::Conflatable
    );
    depth_in(&sink, 3);
    depth_in(&sink, 4);
    // Setting the same floor again, and a floor on a lane that is lossless already, are no-ops.
    assert_eq!(
        sink.set_delivery(opened.k, StreamLabel::Depth, DataClientSinkDelivery::Lossless),
        DataClientSinkDelivery::Lossless
    );
    sink.set_delivery(opened.k, StreamLabel::Quotes, DataClientSinkDelivery::Lossless);
    let frames = drain(&sink);
    match frames.as_slice() {
        [
            StreamDown::Depth { sequence: 2, .. },
            StreamDown::Delivery {
                k,
                lane: StreamLabel::Depth,
                class: DataClientSinkDelivery::Lossless,
            },
            StreamDown::Depth { sequence: 3, .. },
            StreamDown::Depth { sequence: 4, .. },
        ] => assert_eq!(*k, opened.k),
        other => panic!("{other:?}"),
    }

    // Relaxing is announced too, and the frames after it are latest-wins again.
    assert_eq!(
        sink.set_delivery(opened.k, StreamLabel::Depth, DataClientSinkDelivery::Conflatable),
        DataClientSinkDelivery::Lossless
    );
    depth_in(&sink, 5);
    depth_in(&sink, 6);
    let frames = drain(&sink);
    match frames.as_slice() {
        [
            StreamDown::Delivery { class: DataClientSinkDelivery::Conflatable, .. },
            StreamDown::Depth { sequence: 6, .. },
        ] => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_raised_depth_flood_is_disclosed_through_the_gap_ledger_never_dropped_silently() {
    let depth_cost = StreamQueuePayload::Depth {
        tick_size: 0.5,
        bids: vec![L2BookLevel::new(100.0, 1.0)],
        asks: vec![L2BookLevel::new(100.5, 1.0)],
        timestamp: 0,
    }
    .cost();
    let sink = DataClientSinkStream::new("binance", limits(2 * depth_cost, 1 << 15));
    let opened = sink.open_sub("BTCUSDT").expect("open");
    sink.set_delivery(opened.k, StreamLabel::Depth, DataClientSinkDelivery::Lossless);
    sink.sub_ok(1, "BTCUSDT", opened);
    for ts in 1..=9 {
        depth_in(&sink, ts);
    }
    let frames = drain(&sink);
    let kept = depth_sequences(&frames);
    let lost: u64 = frames
        .iter()
        .filter_map(|f| match f {
            StreamDown::Gap { verb: crate::wire::StreamGapVerb::Depth, dropped, .. } => {
                Some(*dropped)
            }
            _ => None,
        })
        .sum();
    assert_eq!(kept, vec![8, 9]);
    assert_eq!(kept.len() as u64 + lost, 9, "every snapshot is delivered or owed as a Gap");
    assert_eq!(sink.summary().queue.superseded, 0);
    assert_eq!(sink.summary().queue.lossless_evicted, 7);
}

fn book_delta(seq: u64) -> L2BookUpdate {
    L2BookUpdate {
        timestamp: seq as i64,
        local_timestamp: 0,
        sequence: seq,
        kind: vike_marketdata::L2BookUpdateKind::Delta,
        tick_size: 0.5,
        bids: vec![L2BookLevel::new(100.0, seq as f64)],
        asks: Vec::new(),
        symbol: "BTCUSDT".into(),
    }
}

/// **A sender that diffs can learn that its receiver's book diverged**: a book frame lost to the bounded
/// queue moves `book_losses` (the `Gap` it owes is the receiver's news, this is the sender's), a quote lost
/// beside it does not, and an unknown symbol reads zero.
#[test]
fn a_lost_book_frame_moves_the_senders_loss_figure_and_nothing_else_does() {
    let sink = DataClientSinkStream::new("binance", limits(1 << 20, 8));
    assert_eq!(sink.book_losses(Symbol::new("BTCUSDT")), 0, "no key, nothing lost");
    let opened = sink.open_sub("BTCUSDT").expect("open");
    sink.sub_ok(1, "BTCUSDT", opened);
    for seq in 1..=6 {
        sink.book_update(InstrumentKey::new(Venue::Binance, "BTCUSDT"), book_delta(seq));
    }
    assert_eq!(sink.book_losses(Symbol::new("BTCUSDT")), 0, "six deltas fit eight frames");
    // The queue fills with QUOTES: the oldest frame of the pushing key goes, and that frame is a book
    // delta. The loss is the book lane's, whoever pushed.
    for ts in 0..6 {
        sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), tick(ts));
    }
    let after_quotes = sink.book_losses(Symbol::new("BTCUSDT"));
    assert!(after_quotes > 0, "a book delta was evicted by the flood");
    // A flood of quotes that evicts only quotes leaves the book figure alone.
    let out = drain(&sink);
    assert!(out.iter().any(|f| matches!(f, StreamDown::Gap { .. })), "the loss is disclosed too");
    assert_eq!(
        sink.book_losses(Symbol::new("BTCUSDT")),
        after_quotes,
        "a disclosure does not reset the figure"
    );
    for ts in 10..40 {
        sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), tick(ts));
    }
    assert_eq!(
        sink.book_losses(Symbol::new("BTCUSDT")),
        after_quotes,
        "quotes lost, no book frame lost"
    );
}

/// **A funding observation is sent only on a session that asked for it** (`StreamUp::Funding`, its host's
/// `carry_funding`): before the ask it is dropped at the sink, so a subscriber that cannot decode the frame
/// never sees one; after it, it is a conflatable frame like a mark, and of two unsent observations the
/// newest is sent.
#[test]
fn funding_is_carried_only_after_the_subscriber_asked_and_the_newest_unsent_one_wins() {
    let funding = |rate: f64| vike_marketdata::FundingRate {
        timestamp: 1,
        symbol: String::new(),
        rate,
        interval_ms: None,
        next_timestamp: Some(28_800_000),
        predicted: None,
        price: None,
    };
    let sink = DataClientSinkStream::new("binance", big());
    let opened = sink.open_sub("BTCUSDT.P").expect("open");
    sink.sub_ok(1, "BTCUSDT.P", opened);
    sink.funding(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), funding(0.0001));
    assert!(
        matches!(drain(&sink).as_slice(), [StreamDown::SubscribeOk { .. }]),
        "no funding frame before the ask"
    );
    sink.carry_funding();
    sink.funding(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), funding(0.0002));
    sink.funding(InstrumentKey::new(Venue::Binance, "BTCUSDT.P"), funding(0.0003));
    match drain(&sink).as_slice() {
        [StreamDown::Funding { k, funding: f, .. }] => {
            assert_eq!(*k, opened.k);
            assert_eq!(f.rate.to_bits(), 0.0003_f64.to_bits(), "latest-wins");
        }
        other => panic!("{other:?}"),
    }
}

/// **A fill crosses as ONE frame only on a session that asked for it** (`StreamUp::BarFill`, its host's
/// `carry_bar_fill`, MOM-6): before the ask each bar is the plain `BarClose` an older subscriber reads, the bytes it
/// always read; after it the fill is one `BarFill` on the series' close sequence, so the close after it follows with
/// no hole. An empty fill says nothing.
#[test]
fn a_fill_is_one_frame_only_after_the_subscriber_asked_and_plain_closes_before() {
    let sink = DataClientSinkStream::new("binance", big());
    let opened = sink.open_sub("BTCUSDT").expect("open");
    sink.sub_ok(1, "BTCUSDT", opened);
    let series = SeriesKey::from_words("binance", "BTCUSDT", "1m").expect("a series");
    sink.fill_bars(series, vec![bar(60_000), bar(120_000)]);
    match drain(&sink).as_slice() {
        [
            StreamDown::SubscribeOk { .. },
            StreamDown::BarClose { sequence: 1, bar: a, close_ms: None, .. },
            StreamDown::BarClose { sequence: 2, bar: b, close_ms: None, .. },
        ] => assert_eq!((a.timestamp, b.timestamp), (60_000, 120_000)),
        other => panic!("before the ask a fill is plain closes: {other:?}"),
    }
    sink.carry_bar_fill();
    sink.fill_bars(series, Vec::new());
    sink.fill_bars(series, vec![bar(180_000), bar(240_000)]);
    sink.close_bar(series, bar(300_000));
    match drain(&sink).as_slice() {
        [
            StreamDown::BarFill { k, sequence: 3, bars, more: false, .. },
            StreamDown::BarClose { sequence: 4, .. },
        ] => {
            assert_eq!(*k, opened.k);
            let stamps: Vec<i64> = bars.iter().map(|b| b.timestamp).collect();
            assert_eq!(stamps, [180_000, 240_000]);
        }
        other => panic!("after the ask a fill is one frame on the close sequence: {other:?}"),
    }
}

/// **A session's data frame carries its key's name to the writer**: the writer leaves a frame's name out only
/// against the name the subscriber bound from the key's `SubscribeOk`, and keys a tick with the session venue's code.
#[test]
fn a_sessions_tick_carries_its_keys_name_to_the_writer() {
    let sink = DataClientSinkStream::new("binance", big());
    let opened = sink.open_sub("BTCUSDT").expect("open");
    sink.sub_ok(1, "BTCUSDT", opened);
    sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), tick(1));
    let mut names = Vec::new();
    while let StreamSinkNext::Frame(taken) = sink.next(Duration::from_millis(1)) {
        if matches!(taken.item, StreamQueueItem::Data { .. }) {
            names.push(taken.name);
        }
    }
    assert_eq!(names, [Some(Symbol::new("BTCUSDT"))]);
    assert_eq!(sink.venue_code(), Some(vike_model::Venue::Binance.code()));
    assert_eq!(DataClientSinkStream::new("no-such-venue", big()).venue_code(), None);
}

/// **A long churn of subscriptions keeps the sender's table as small as the keys held at once, and never hands a wire
/// id out twice**: a freed key's row is reused, its id is not, so a symbol subscribed again gets a new `k` while the
/// queue holds no more rows than keys.
#[test]
fn a_long_churn_keeps_the_table_bounded_and_never_reuses_a_wire_id() {
    let sink = DataClientSinkStream::new("binance", big());
    let held = sink.open_sub("BTCUSDT").expect("open");
    sink.sub_ok(1, "BTCUSDT", held);
    let mut ids = Vec::new();
    for i in 0..5_000_u64 {
        let symbol = format!("SYM{}", i % 3);
        let opened = sink.open_sub(&symbol).expect("open");
        sink.sub_ok(i + 2, &symbol, opened);
        let ts = i64::try_from(i).expect("a small index");
        sink.quote(InstrumentKey::new(Venue::Binance, &symbol), tick(ts));
        sink.quote(InstrumentKey::new(Venue::Binance, "BTCUSDT"), tick(ts));
        loop {
            match sink.next(Duration::ZERO) {
                StreamSinkNext::Frame(taken) => {
                    if let StreamQueueItem::Control(StreamQueueControl::SubscribeOk { k, .. }) =
                        taken.item
                    {
                        ids.push(k);
                    } else {
                        assert!(taken.name.is_some(), "a bound key's tick carries its name");
                    }
                }
                StreamSinkNext::Idle => break,
                other => panic!("{other:?}"),
            }
        }
        sink.sub_ended(&symbol);
        let rows = sink.lock().queue.key_rows();
        assert!(rows <= 2, "{rows} rows for two keys held at once, after {} bound", i + 2);
    }
    assert_eq!(ids.len(), 5_001, "every subscription was acknowledged");
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "a wire id was handed out twice");
    assert_eq!(
        sink.book_losses(Symbol::new("BTCUSDT")),
        0,
        "the held key kept its books throughout"
    );
}
