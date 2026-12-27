//! One accept and one terminal per order, whoever reports it: the command loop, the venue's stream, the replay.

use super::*;

#[test]
fn one_cancelled_order_reaches_the_ring_as_one_accept_and_one_terminal_whoever_reports_it() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    // The v0.1.88 node's evidence, in the order the producers speak: the loop's accept, the stream's NEW row,
    // the loop's cancel answer, the stream's CANCELED row, the gap-sentinel's replay after the command, and the
    // replay after the NEXT command (the history window is re-listed every time).
    for e in [
        loop_accepted("c1"),
        stream_accepted("c1"),
        loop_canceled("c1"),
        venue_canceled("c1"),
        venue_canceled("c1"),
        stream_accepted("c1"),
        venue_canceled("c1"),
        accepted("marker"),
    ] {
        assert!(adapter.emit(e));
    }
    let got = until_marker(&opened.lease);
    assert_eq!(
        lines(&got),
        ["accepted c1", "canceled c1 ts=0", "accepted marker"],
        "one record per fact"
    );
    assert_eq!(
        got.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
        [1, 2, 3],
        "a repeat takes no seq: the numbering has no hole"
    );
    assert_eq!(
        hub.session_repeats(vike_execution::testing::account_key("binance")),
        Some(OnceMemoryRepeats { accepted: 2, terminal: 3, fill: 0 }),
        "and every repeat dropped is counted, by class (the retire line of the session reports it)"
    );
}

#[test]
fn the_stream_row_that_beats_the_rest_answer_is_the_one_record() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    for e in [
        loop_accepted("c1"),
        venue_canceled("c1"),
        loop_canceled("c1"),
        venue_canceled("c1"),
        accepted("marker"),
    ] {
        assert!(adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&opened.lease)),
        ["accepted c1", "canceled c1 ts=1700000000050", "accepted marker"]
    );
}

#[test]
fn a_lone_event_of_every_class_passes_untouched() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let reject = Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: key("r1"),
        timestamp: 1,
        error: None,
    });
    let advisory = Event::OrderCancelRejected(OrderCancelRejected {
        order_client_id: key("c3"),
        timestamp: 0,
        error: None,
    });
    for e in [
        // A lone accept.
        loop_accepted("c1"),
        // A terminal for an order this ring never saw accepted (a restart, a rebuilt adapter): not a repeat,
        // and stating it twice is the venue's doing, not this door's to judge.
        venue_canceled("c2"),
        venue_canceled("c2"),
        // Rejects and advisories are never judged.
        reject.clone(),
        reject,
        advisory.clone(),
        advisory,
        accepted("marker"),
    ] {
        assert!(adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&opened.lease)),
        [
            "accepted c1",
            "canceled c2 ts=1700000000050",
            "canceled c2 ts=1700000000050",
            "rejected r1",
            "rejected r1",
            "cancel-rejected c3",
            "cancel-rejected c3",
            "accepted marker",
        ]
    );
}

#[test]
fn the_same_order_client_id_on_another_account_is_not_a_repeat() {
    let lane =
        TradeLaneScript::new(&["binance"]).with_tier("binance", Some("ALT"), Ok(AccountTier::Demo));
    let hub = hub(&lane);
    let (default, default_adapter) = up(&hub, &lane, None);
    let (alt, alt_adapter) = up(&hub, &lane, Some("ALT"));
    // The default account's order ends first; the other account then reports an order client id of the same spelling.
    for e in [loop_accepted("c1"), loop_canceled("c1"), venue_canceled("c1"), accepted("marker")] {
        assert!(default_adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&default.lease)),
        ["accepted c1", "canceled c1 ts=0", "accepted marker"]
    );
    for e in [loop_accepted("c1"), loop_canceled("c1"), venue_canceled("c1"), accepted("marker")] {
        assert!(alt_adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&alt.lease)),
        ["accepted c1", "canceled c1 ts=0", "accepted marker"],
        "the other account's order is its own: nothing of it is dropped"
    );
}

#[test]
fn a_venue_row_of_another_word_after_the_loops_cancel_is_a_disagreement_and_is_kept_once() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    // The loop said Canceled before the venue spoke; the venue then says Expired (the order's final state
    // differs), once from the stream and again from the replay. The venue has spoken: nothing more passes.
    for e in [
        loop_accepted("c1"),
        loop_canceled("c1"),
        venue_expired("c1"),
        venue_expired("c1"),
        venue_canceled("c1"),
        accepted("marker"),
    ] {
        assert!(adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&opened.lease)),
        ["accepted c1", "canceled c1 ts=0", "expired c1 ts=1700000000060", "accepted marker"]
    );
}

#[test]
fn a_client_that_comes_back_with_its_cursor_does_not_make_a_replayed_row_look_new() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (first, adapter) = up(&hub, &lane, None);
    let epoch = first.reply.gateway_epoch;
    for e in [loop_accepted("c1"), loop_canceled("c1"), accepted("marker-1")] {
        assert!(adapter.emit(e));
    }
    // Wait for the forwarder to stamp all three.
    let deadline = Instant::now() + WAIT;
    while hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_none_or(|s| s.last_sequence < 3)
    {
        assert!(Instant::now() < deadline, "the ring never reached 3");
        std::thread::sleep(Duration::from_millis(5));
    }
    first.lease.close();
    first.lease.finish();
    let second = hub
        .open(request(
            None,
            Some(EventRingCursor { gateway_epoch: epoch, sequence: 3, timestamp_ms: 0 }),
        ))
        .expect("accepted");
    // The reconnect's gap-sentinel re-lists the closed order.
    for e in [stream_accepted("c1"), venue_canceled("c1"), accepted("marker")] {
        assert!(adapter.emit(e));
    }
    assert_eq!(lines(&until_marker(&second.lease)), ["accepted marker"]);
}

#[test]
fn a_client_that_cannot_be_replayed_what_it_missed_is_told_every_row_again() {
    // It reconciles and may leave an order UNKNOWN; the venue's own row is what resolves that, so no row may
    // be taken for a repeat of one this client never got.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (first, adapter) = up(&hub, &lane, None);
    let epoch = first.reply.gateway_epoch;
    for e in [loop_accepted("c1"), loop_canceled("c1")] {
        assert!(adapter.emit(e));
    }
    let deadline = Instant::now() + WAIT;
    while hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_none_or(|s| s.last_sequence < 2)
    {
        assert!(Instant::now() < deadline, "the ring never reached 2");
        std::thread::sleep(Duration::from_millis(5));
    }
    first.lease.close();
    first.lease.finish();
    // A cursor of another epoch is no cursor (`ReplayUnavailable`).
    let second = hub
        .open(request(
            None,
            Some(EventRingCursor { gateway_epoch: epoch ^ 1, sequence: 2, timestamp_ms: 0 }),
        ))
        .expect("accepted");
    for e in [venue_canceled("c1"), accepted("marker")] {
        assert!(adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&second.lease)),
        ["canceled c1 ts=1700000000050", "accepted marker"],
        "the venue's own row reaches the client that cannot be replayed"
    );
}

#[test]
fn an_order_client_id_submitted_again_after_the_adapter_restarted_is_a_new_life_and_its_accept_and_terminal_arrive()
 {
    // The Submit dedup set is per ADAPTER: a changed start (or a panic rebuild) empties it, so `submit --order-client-id c1`
    // is admitted again while the first-wins memory still holds the first life of `c1` as ended. Taken for the
    // first life's repeats, the second life's accept and cancel would be dropped, the node's order would stick
    // at Initialized and the stuck-order watchdog could reject a live resting order.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, first) = up(&hub, &lane, None);
    assert_eq!(
        opened.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c1") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(wait_until(WAIT, || first.submitted().len() == 1), "the first life's submit was sent");
    for e in [loop_accepted("c1"), loop_canceled("c1")] {
        assert!(first.emit(e));
    }
    assert_eq!(
        events(&opened.lease, 2).into_iter().map(|(_, l)| l).collect::<Vec<_>>(),
        ["accepted c1", "canceled c1 ts=0"],
        "the first life"
    );
    // A different start tears the adapter down and starts another: a new dispatch thread, an empty dedup set.
    let mut other = start_args();
    other.rid = 8;
    other.symbol = "ETHUSDT".into();
    other.route_key = vike_execution::testing::account_key("binance");
    opened.lease.handle(TradeUp::AdapterStart(other));
    await_reply(&opened.lease, 8);
    let second = lane.adapter("binance", None).expect("the restarted adapter");
    assert_eq!(
        opened.lease.handle(TradeUp::Submit { command_sequence: 2, order: order("c1") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(
        wait_until(WAIT, || second.submitted().len() == 1),
        "the same order client id was admitted again"
    );
    for e in [loop_accepted("c1"), loop_canceled("c1"), accepted("marker")] {
        assert!(second.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&opened.lease)),
        ["accepted c1", "canceled c1 ts=0", "accepted marker"],
        "the second life of the order client id arrives whole"
    );
}

#[test]
fn an_accept_that_names_no_venue_order_is_not_remembered_so_the_venues_stamped_cancel_still_arrives()
 {
    // The resolver's optimistic answer to an UNKNOWN submit names no venue order. The client keeps such an order
    // UNKNOWN and states the loop's synthetic cancel of it as an advisory; the venue's own stamped cancel is what
    // ends it. Remembering the bare accept made that stamped cancel read as a same-word repeat of the synthetic one.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    for e in [accepted("c1"), loop_canceled("c1"), venue_canceled("c1"), accepted("marker")] {
        assert!(adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&opened.lease)),
        ["accepted c1", "canceled c1 ts=0", "canceled c1 ts=1700000000050", "accepted marker"]
    );
}

#[test]
fn an_order_older_than_the_memory_is_forgotten_and_its_replayed_row_passes_again() {
    // The horizon: the memory holds `dedup_order_client_ids` orders, first in first out.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, TradeConfig { dedup_order_client_ids: 3, ..hub_config() });
    let (opened, adapter) = up(&hub, &lane, None);
    for n in 1..=4 {
        assert!(adapter.emit(loop_accepted(&format!("c{n}"))));
        assert!(adapter.emit(loop_canceled(&format!("c{n}"))));
    }
    // The replay re-lists c4 (still remembered: dropped) and c1 (pushed out by c4: a first report again).
    for e in [venue_canceled("c4"), venue_canceled("c1"), accepted("marker")] {
        assert!(adapter.emit(e));
    }
    assert_eq!(
        lines(&until_marker(&opened.lease)),
        [
            "accepted c1",
            "canceled c1 ts=0",
            "accepted c2",
            "canceled c2 ts=0",
            "accepted c3",
            "canceled c3 ts=0",
            "accepted c4",
            "canceled c4 ts=0",
            "canceled c1 ts=1700000000050",
            "accepted marker",
        ]
    );
}
