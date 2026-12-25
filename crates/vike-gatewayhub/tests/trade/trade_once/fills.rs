//! FILLS: one record per EXECUTION, dropped only when it is certainly the same one.

use super::*;

// ---- FILLS: one record per EXECUTION ---------------------------------------------------------------------------
//
// The evidence (v0.1.88 node, 2026-10-25): `FillEvent 25115f7a14 0.001@80512` twice in a row in `recent`. The engine
// drops the second by its exec id, so the books were right; the journal and the ring kept both. A fill is money, so
// the door drops one only when it is CERTAINLY the same execution: the same exec id, the same order and the same
// quantity and price (the commission and the time are restated by a replay and are not part of the identity).

const QTY: f64 = 0.001;
const PX: f64 = 80_512.0;

/// One execution as a venue states it.
fn execution(order_client_id: &str, exec: &str, qty: f64, px: f64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::new(exec).expect("a non-empty exec id"),
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.01,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: Default::default(),
        timestamp: 1_700_000_000_100,
        mark_price: None,
        position_side: Default::default(),
    }
}

/// The bare execution report (`Event::Fill`).
fn fill(order_client_id: &str, exec: &str, qty: f64, px: f64) -> Event {
    Event::Fill(execution(order_client_id, exec, qty, px))
}

/// The wrap of a fill that does not finish the order.
fn partial(order_client_id: &str, exec: &str, qty: f64, px: f64) -> Event {
    Event::OrderPartiallyFilled(OrderPartiallyFilled {
        order_client_id: key(order_client_id),
        fill: execution(order_client_id, exec, qty, px),
        timestamp: 1_700_000_000_100,
    })
}

/// The wrap of the fill that finishes the order.
fn filled(order_client_id: &str, exec: &str, qty: f64, px: f64) -> Event {
    Event::OrderFilled(OrderFilled {
        order_client_id: key(order_client_id),
        fill: execution(order_client_id, exec, qty, px),
        timestamp: 1_700_000_000_100,
    })
}

/// A replay's row of the same execution: the commission and the time are restated (the history row carries its own).
fn replayed(event: &Event) -> Event {
    let restate =
        |f: &FillEvent| FillEvent { commission: 0.0, timestamp: f.timestamp + 5_000, ..f.clone() };
    match event {
        Event::Fill(f) => Event::Fill(restate(f)),
        Event::OrderPartiallyFilled(p) => Event::OrderPartiallyFilled(OrderPartiallyFilled {
            fill: restate(&p.fill),
            timestamp: p.timestamp + 5_000,
            ..p.clone()
        }),
        Event::OrderFilled(w) => Event::OrderFilled(OrderFilled {
            fill: restate(&w.fill),
            timestamp: w.timestamp + 5_000,
            ..w.clone()
        }),
        other => other.clone(),
    }
}

/// Emit `events` then the marker through `adapter`, and read what the lease would write up to the marker.
fn through(
    lease: &TradeLeaseHold,
    adapter: &ScriptedAdapter,
    events: impl IntoIterator<Item = Event>,
) -> Vec<(u64, String)> {
    for e in events {
        assert!(adapter.emit(e));
    }
    assert!(adapter.emit(accepted("marker")));
    until_marker(lease)
}

#[test]
fn one_execution_reaches_the_ring_once_whoever_reports_it() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let (bare, wrap) = (fill("c1", "t1", QTY, PX), filled("c1", "t1", QTY, PX));
    let got = through(
        &opened.lease,
        &adapter,
        [
            loop_accepted("c1"),
            // The stream's own report of the execution ...
            bare.clone(),
            wrap.clone(),
            // ... the gap-sentinel's replay after the command, with the commission and the time the history row restates ...
            replayed(&bare),
            replayed(&wrap),
            // ... and the replay after the NEXT command (the window is re-listed every time).
            bare,
            wrap,
        ],
    );
    assert_eq!(
        lines(&got),
        ["accepted c1", "fill c1 t1 0.001@80512", "filled c1 t1 0.001@80512", "accepted marker"],
        "one record per execution"
    );
    assert_eq!(
        got.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
        [1, 2, 3, 4],
        "a repeat takes no seq: the numbering has no hole"
    );
    assert_eq!(
        hub.session_repeats(vike_execution::testing::account_key("binance")),
        Some(OnceMemoryRepeats { accepted: 0, terminal: 0, fill: 4 }),
        "and every repeat dropped is counted (the retire line of the session reports it)"
    );
}

#[test]
fn two_partial_fills_of_one_order_with_different_execution_ids_both_pass() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let got = through(
        &opened.lease,
        &adapter,
        [
            loop_accepted("c1"),
            fill("c1", "t1", 0.4, PX),
            partial("c1", "t1", 0.4, PX),
            fill("c1", "t2", 0.6, PX),
            filled("c1", "t2", 0.6, PX),
            // A replay of the first one only: the second one must not hide behind it.
            fill("c1", "t1", 0.4, PX),
            partial("c1", "t1", 0.4, PX),
        ],
    );
    assert_eq!(
        lines(&got),
        [
            "accepted c1",
            "fill c1 t1 0.4@80512",
            "partial c1 t1 0.4@80512",
            "fill c1 t2 0.6@80512",
            "filled c1 t2 0.6@80512",
            "accepted marker"
        ]
    );
}

#[test]
fn two_different_executions_with_the_same_numbers_and_the_same_order_both_pass() {
    // The same quantity at the same price on the same order, twice: two executions, told apart by their exec ids.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let got = through(
        &opened.lease,
        &adapter,
        [
            loop_accepted("c1"),
            fill("c1", "t1", QTY, PX),
            fill("c1", "t2", QTY, PX),
            // Only the replay of the second is a repeat.
            fill("c1", "t2", QTY, PX),
        ],
    );
    assert_eq!(
        lines(&got),
        ["accepted c1", "fill c1 t1 0.001@80512", "fill c1 t2 0.001@80512", "accepted marker"]
    );
}

#[test]
fn an_execution_id_that_comes_back_with_other_numbers_or_for_another_order_is_not_a_repeat() {
    // Not CERTAINLY the same execution, so it passes; and it does not take the first one's place in the memory.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let got = through(
        &opened.lease,
        &adapter,
        [
            loop_accepted("c1"),
            loop_accepted("c2"),
            fill("c1", "t1", QTY, PX),
            fill("c1", "t1", 0.002, PX),
            fill("c1", "t1", QTY, 80_513.0),
            fill("c2", "t1", QTY, PX),
            // The first one's own replay is still a repeat.
            fill("c1", "t1", QTY, PX),
        ],
    );
    assert_eq!(
        lines(&got),
        [
            "accepted c1",
            "accepted c2",
            "fill c1 t1 0.001@80512",
            "fill c1 t1 0.002@80512",
            "fill c1 t1 0.001@80513",
            "fill c2 t1 0.001@80512",
            "accepted marker"
        ]
    );
}

#[test]
fn a_fill_of_an_order_this_ring_never_saw_accepted_is_never_judged() {
    // A restart, a rebuilt adapter, a venue that fills with no accept, an accept that names no venue order: the
    // fills of such an order pass however often they come (and nothing of them is remembered).
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let got = through(
        &opened.lease,
        &adapter,
        [
            accepted("u1"),
            fill("u1", "t1", QTY, PX),
            fill("u1", "t1", QTY, PX),
            fill("ghost", "t2", QTY, PX),
            fill("ghost", "t2", QTY, PX),
            filled("ghost", "t2", QTY, PX),
            filled("ghost", "t2", QTY, PX),
        ],
    );
    assert_eq!(
        lines(&got),
        [
            "accepted u1",
            "fill u1 t1 0.001@80512",
            "fill u1 t1 0.001@80512",
            "fill ghost t2 0.001@80512",
            "fill ghost t2 0.001@80512",
            "filled ghost t2 0.001@80512",
            "filled ghost t2 0.001@80512",
            "accepted marker"
        ]
    );
    assert_eq!(
        hub.session_repeats(vike_execution::testing::account_key("binance")),
        Some(OnceMemoryRepeats::default())
    );
}

#[test]
fn a_wrap_that_overtook_its_accept_is_not_remembered_so_the_redelivery_after_it_still_arrives() {
    // The engine refuses a wrap that finds its order still Submitted WITHOUT burning the exec id; the sentinel's
    // redelivery after the accept is what completes the order (`known_gap_a_fill_that_finds_the_order_submitted_is_
    // refused_and_not_kept`, vike-execution). Dropping that redelivery would leave the order Accepted for ever.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let got = through(
        &opened.lease,
        &adapter,
        [
            filled("c1", "t1", QTY, PX),
            loop_accepted("c1"),
            // The redelivery: the engine takes it now.
            filled("c1", "t1", QTY, PX),
            // And the one after that is a repeat.
            filled("c1", "t1", QTY, PX),
        ],
    );
    assert_eq!(
        lines(&got),
        ["filled c1 t1 0.001@80512", "accepted c1", "filled c1 t1 0.001@80512", "accepted marker"]
    );
}

#[test]
fn a_non_finite_commission_is_not_remembered_so_the_corrected_retransmission_arrives() {
    // The engine refuses it BEFORE it burns the exec id, so a well-formed retransmission must still fold.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let poisoned =
        Event::Fill(FillEvent { commission: f64::NAN, ..execution("c1", "t1", QTY, PX) });
    let got = through(
        &opened.lease,
        &adapter,
        [loop_accepted("c1"), poisoned, fill("c1", "t1", QTY, PX), fill("c1", "t1", QTY, PX)],
    );
    assert_eq!(
        lines(&got),
        ["accepted c1", "fill c1 t1 0.001@80512", "fill c1 t1 0.001@80512", "accepted marker"]
    );
}

#[test]
fn an_empty_execution_id_cannot_exist_so_no_fill_is_taken_for_a_repeat_of_nothing() {
    // The type forbids it at every door: the constructor, and the wire (a venue frame, a journal row).
    assert!(TradeId::new("").is_err());
    let mut json =
        in_table(|| serde_json::to_value(fill("c1", "t1", QTY, PX))).expect("an event serialises");
    json["trade_id"] = serde_json::Value::String(String::new());
    assert!(
        in_table(|| serde_json::from_value::<Event>(json)).is_err(),
        "an empty exec id does not deserialise"
    );
}

#[test]
fn a_fill_that_names_no_order_is_never_judged() {
    // A foreign execution (no order client id of ours) is the reconcile's business, not this door's.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, adapter) = up(&hub, &lane, None);
    let got = through(
        &opened.lease,
        &adapter,
        [
            fill("", "t1", QTY, PX),
            fill("", "t1", QTY, PX),
            filled("", "t1", QTY, PX),
            filled("", "t1", QTY, PX),
        ],
    );
    assert_eq!(
        lines(&got),
        [
            "fill  t1 0.001@80512",
            "fill  t1 0.001@80512",
            "filled  t1 0.001@80512",
            "filled  t1 0.001@80512",
            "accepted marker"
        ]
    );
}

#[test]
fn the_same_execution_id_on_another_account_is_not_a_repeat() {
    let lane =
        TradeLaneScript::new(&["binance"]).with_tier("binance", Some("ALT"), Ok(AccountTier::Demo));
    let hub = hub(&lane);
    let (default, default_adapter) = up(&hub, &lane, None);
    let (alt, alt_adapter) = up(&hub, &lane, Some("ALT"));
    let one = [loop_accepted("c1"), fill("c1", "t1", QTY, PX), fill("c1", "t1", QTY, PX)];
    assert_eq!(
        lines(&through(&default.lease, &default_adapter, one.clone())),
        ["accepted c1", "fill c1 t1 0.001@80512", "accepted marker"]
    );
    // Venue ids are per account (and on some venues per symbol): the other account's execution is its own.
    assert_eq!(
        lines(&through(&alt.lease, &alt_adapter, one)),
        ["accepted c1", "fill c1 t1 0.001@80512", "accepted marker"],
        "the other account's execution is its own: nothing of it is dropped"
    );
}

#[test]
fn a_client_that_comes_back_with_its_cursor_does_not_make_a_replayed_fill_look_new() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (first, adapter) = up(&hub, &lane, None);
    let epoch = first.reply.gateway_epoch;
    for e in [
        loop_accepted("c1"),
        fill("c1", "t1", QTY, PX),
        filled("c1", "t1", QTY, PX),
        accepted("marker-1"),
    ] {
        assert!(adapter.emit(e));
    }
    let deadline = Instant::now() + WAIT;
    while hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_none_or(|s| s.last_sequence < 4)
    {
        assert!(Instant::now() < deadline, "the ring never reached 4");
        std::thread::sleep(Duration::from_millis(5));
    }
    first.lease.close();
    first.lease.finish();
    let second = hub
        .open(request(
            None,
            Some(EventRingCursor { gateway_epoch: epoch, sequence: 4, timestamp_ms: 0 }),
        ))
        .expect("accepted");
    // The reconnect's gap-sentinel re-lists the closed order.
    let got = through(
        &second.lease,
        &adapter,
        [replayed(&fill("c1", "t1", QTY, PX)), replayed(&filled("c1", "t1", QTY, PX))],
    );
    assert_eq!(lines(&got), ["accepted marker"], "the client already holds both");
}

#[test]
fn a_client_that_cannot_be_replayed_what_it_missed_is_told_the_execution_again() {
    // Permissive by design: the memory is cleared with the client's view of the ring, so the venue's own row
    // reaches a client that never got the first report.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (first, adapter) = up(&hub, &lane, None);
    let epoch = first.reply.gateway_epoch;
    for e in [loop_accepted("c1"), fill("c1", "t1", QTY, PX)] {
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
    let got = through(&second.lease, &adapter, [replayed(&fill("c1", "t1", QTY, PX))]);
    assert_eq!(
        lines(&got),
        ["fill c1 t1 0.001@80512", "accepted marker"],
        "the venue's row reaches the client that never got the first report"
    );
    // Cleared means the order is unwitnessed again: its fills pass until an accept makes it known, as before.
    let got = through(&second.lease, &adapter, [replayed(&fill("c1", "t1", QTY, PX))]);
    assert_eq!(lines(&got), ["fill c1 t1 0.001@80512", "accepted marker"]);
}

#[test]
fn a_stalled_lease_whose_unread_fill_the_ring_evicted_gets_the_venues_restatement_of_it() {
    // The clear must not wait for the writer's next pull: the venue restates the fill that fell out unread BEFORE
    // the writer reads again, and the memory (which still holds the original) would drop the restatement. The
    // lease here never reads at all.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, TradeConfig { ring_events: 4, ..hub_config() });
    let (_opened, adapter) = up(&hub, &lane, None);
    for e in [loop_accepted("c1"), fill("c1", "t1", QTY, PX)] {
        assert!(adapter.emit(e));
    }
    for n in 1..=6 {
        assert!(adapter.emit(loop_accepted(&format!("x{n}"))));
    }
    let deadline = Instant::now() + WAIT;
    while hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_none_or(|s| s.last_sequence < 8)
    {
        assert!(Instant::now() < deadline, "the ring never reached 8");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The venue restates the execution (the gap-sentinel's replay): it must take the next seq.
    assert!(adapter.emit(replayed(&fill("c1", "t1", QTY, PX))));
    let deadline = Instant::now() + WAIT;
    while hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_none_or(|s| s.last_sequence < 9)
    {
        assert!(
            Instant::now() < deadline,
            "the restatement was dropped as a repeat of a fill the lease never read"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        hub.session_repeats(vike_execution::testing::account_key("binance")).map(|r| r.fill),
        Some(0)
    );
}

#[test]
fn a_lease_the_ring_overran_forgets_what_it_held_so_the_fill_that_fell_out_unread_comes_back() {
    // A slow attached lease whose unread events the ring evicts is told to reconcile (`ReplayUnavailable`), the
    // way an open without a replayable cursor is; the venue's own redelivery of the fill that fell out is what
    // recovers it, so the memory must let that redelivery through.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, TradeConfig { ring_events: 4, ..hub_config() });
    let (opened, adapter) = up(&hub, &lane, None);
    for e in [loop_accepted("c1"), fill("c1", "t1", QTY, PX)] {
        assert!(adapter.emit(e));
    }
    // Six more events push the first two out of the 4-event ring before the lease reads any of them.
    for n in 1..=6 {
        assert!(adapter.emit(loop_accepted(&format!("x{n}"))));
    }
    let deadline = Instant::now() + WAIT;
    while hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_none_or(|s| s.last_sequence < 8)
    {
        assert!(Instant::now() < deadline, "the ring never reached 8");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The lease reads: the gap is found and the memory is cleared with it.
    let deadline = Instant::now() + WAIT;
    loop {
        if let TradeLeaseHoldNext::Frame(TradeDown::ReplayUnavailable { .. }) =
            opened.lease.next(Duration::from_millis(100))
        {
            break;
        }
        assert!(Instant::now() < deadline, "no ReplayUnavailable");
    }
    // The redelivery of the fill that fell out unread is a first report, not a repeat.
    assert!(adapter.emit(loop_accepted("c1")));
    let got = through(&opened.lease, &adapter, [fill("c1", "t1", QTY, PX)]);
    assert!(
        lines(&got).contains(&"fill c1 t1 0.001@80512"),
        "the redelivered fill reached the lease: {got:?}"
    );
}

#[test]
fn what_fell_out_of_the_ring_unread_is_told_to_the_adapters_lane() {
    // The redelivery the cleared memory lets through comes from the shared exec loop's history replay, which sends
    // each fill ONCE (`vike_bridge_core::exec_actor::run_loop`) until its lane hears that events fell out unread
    // (`EventSender::lost_unread`): a lease the ring overran, and an open whose cursor the ring evicted past (until
    // 2026-12-20 told nothing: the replay never sent the fill again and only reconcile found it). A client with no
    // cursor read nothing here, so nothing fell out for it.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, TradeConfig { ring_events: 4, ..hub_config() });
    let (first, adapter) = up(&hub, &lane, None);
    let epoch = first.reply.gateway_epoch;
    for e in [loop_accepted("c1"), fill("c1", "t1", QTY, PX)] {
        assert!(adapter.emit(e));
    }
    assert_eq!(adapter.lost_unread(), 0, "nothing fell out yet");
    // Six more events push the first two out of the 4-event ring before the lease reads any of them.
    for n in 1..=6 {
        assert!(adapter.emit(loop_accepted(&format!("x{n}"))));
    }
    assert!(wait_until(WAIT, || adapter.lost_unread() > 0), "the overrun was never told");
    first.lease.close();
    first.lease.finish();
    let told = adapter.lost_unread();
    let fresh = hub.open(request(None, None)).expect("accepted");
    assert_eq!(adapter.lost_unread(), told, "a client with no cursor lost nothing here");
    fresh.lease.close();
    fresh.lease.finish();
    let stale = EventRingCursor { gateway_epoch: epoch, sequence: 1, timestamp_ms: 0 };
    let _behind = hub.open(request(None, Some(stale))).expect("accepted");
    assert!(adapter.lost_unread() > told, "an open behind the ring's floor was told");
}

#[test]
fn an_order_client_id_submitted_again_is_a_new_life_and_the_marker_fill_a_venue_mints_from_the_order_client_id_arrives_again()
 {
    // ig mints its fallback exec id from the order client id alone (ctrader minted a zero-quantity terminal marker,
    // `CTRADER-FSMTERM-<order client id>`, the same way until its partial close came to end `OrderCanceled`): the second life
    // of an order client id states the SAME id. The Submit the dispatch thread admits starts a new life, so the marker is a
    // first report again.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub(&lane);
    let (opened, first) = up(&hub, &lane, None);
    assert_eq!(
        opened.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c1") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(wait_until(WAIT, || first.submitted().len() == 1), "the first life's submit was sent");
    for e in [loop_accepted("c1"), filled("c1", "FSMTERM-c1", 0.0, 0.0)] {
        assert!(first.emit(e));
    }
    assert_eq!(
        events(&opened.lease, 2).into_iter().map(|(_, l)| l).collect::<Vec<_>>(),
        ["accepted c1", "filled c1 FSMTERM-c1 0@0"],
        "the first life"
    );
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
    let got = through(
        &opened.lease,
        &second,
        [
            loop_accepted("c1"),
            filled("c1", "FSMTERM-c1", 0.0, 0.0),
            // Its own repeat is still a repeat.
            filled("c1", "FSMTERM-c1", 0.0, 0.0),
        ],
    );
    assert_eq!(
        lines(&got),
        ["accepted c1", "filled c1 FSMTERM-c1 0@0", "accepted marker"],
        "the second life arrives whole"
    );
}

#[test]
fn an_execution_older_than_the_memory_is_forgotten_and_its_replayed_row_passes_again() {
    // The horizon: the memory holds `dedup_order_client_ids` executions, first in first out.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, TradeConfig { dedup_order_client_ids: 3, ..hub_config() });
    let (opened, adapter) = up(&hub, &lane, None);
    // One order with four executions of the same size.
    let mut script = vec![loop_accepted("c1")];
    for n in 1..=4 {
        script.push(fill("c1", &format!("t{n}"), QTY, PX));
    }
    // The replay re-lists t4 (still remembered: dropped) and t1 (pushed out by t4: a first report again).
    script.push(fill("c1", "t4", QTY, PX));
    script.push(fill("c1", "t1", QTY, PX));
    assert_eq!(
        lines(&through(&opened.lease, &adapter, script)),
        [
            "accepted c1",
            "fill c1 t1 0.001@80512",
            "fill c1 t2 0.001@80512",
            "fill c1 t3 0.001@80512",
            "fill c1 t4 0.001@80512",
            "fill c1 t1 0.001@80512",
            "accepted marker",
        ]
    );
}
