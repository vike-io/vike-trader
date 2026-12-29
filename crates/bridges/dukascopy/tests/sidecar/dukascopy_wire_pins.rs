//! **The goldens of the sidecar pipe, both ways** (plan D's N5″-4): the EXACT line the client writes for every command
//! that names an order (submit, cancel, modify, trigger modify, and the restart's forms: the protection sent again, the
//! venue read before it, the cancel sent again), and the EXACT event the node hears for every answer that names one
//! (the sidecar's own, the death's, the stranded refusal, the read that settles an order a dead sidecar left with no
//! end, and the answers JForex leaves open).
//!
//! The pipe stays TEXT (spec §9 point 3, owner 12-02: the sidecar pipe is the venue's edge): an order's number is
//! rendered right where the client writes a line and parsed right where it reads one, so every line and every event
//! here is the same before and after. The bytes the client wrote are the fake's `<log>.wire`
//! (`src/bin/fake_jforex_bridge.rs`, modes `stop-die-once` and `adopt-die-once`); the events are read through
//! `Ingest::venue_event`, so an event that travels with its order's key reads the same. A time the client stamped with
//! the wall clock reads as [`NOW`].

use std::path::Path;
use std::time::{Duration, Instant};

use crate::support::{BRIDGE, config, launches, resting_stop, wait_until};
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::venue_link::VenueLinkState;
use vike_dukascopy::ExecutionClientDukascopy;
use vike_dukascopy::refusals::RefusalDukascopyOrder;
use vike_dukascopy::test_support::order;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_model::OrderCancelIntent;
use vike_model::events::{
    CancelCause, Event, FillEvent, LiquiditySide, OrderAccepted, OrderCancelRejected,
    OrderCanceled, OrderFilled, OrderModified, OrderModifyRejected, OrderRejected, OrderSubmitted,
    PositionSide,
};
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::test_support::{key, table};
use vike_venues::venue_timings::VenueTimingsReconnect;

/// A restart policy in milliseconds: 40 ms, doubling to 160 ms.
const FAST: VenueTimingsReconnect =
    VenueTimingsReconnect::new(Duration::from_millis(40), Duration::from_millis(160), "a test");

/// The timestamp of an event the client stamped with the wall clock when it made it.
const NOW: i64 = i64::MAX;

/// The submit of `support::order` (a market BUY of 1000 EURUSD), as the client writes it.
fn market_submit(id: &str) -> String {
    format!(
        r#"{{"command":"submit","order":{{"order_client_id":"{id}","venue":"dukascopy","symbol":"EURUSD","side":1,"qty":1000.0,"order_type":"market","price":null,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":1,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false}}}}"#
    )
}

/// The submit of `support::resting_stop` (a reduce-only SELL stop at 1.09), as the client writes it.
fn stop_submit(id: &str) -> String {
    format!(
        r#"{{"command":"submit","order":{{"order_client_id":"{id}","venue":"dukascopy","symbol":"EURUSD","side":-1,"qty":1000.0,"order_type":"stop","price":null,"trigger_price":1.09,"reduce_only":true,"time_in_force":"GTC","gtd_expiry":null,"timestamp":1,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false}}}}"#
    )
}

/// The submit of [`resting_limit`], as the client writes it.
fn limit_submit(id: &str) -> String {
    format!(
        r#"{{"command":"submit","order":{{"order_client_id":"{id}","venue":"dukascopy","symbol":"EURUSD","side":1,"qty":1000.0,"order_type":"limit","price":1.1,"trigger_price":null,"reduce_only":false,"time_in_force":"GTC","gtd_expiry":null,"timestamp":1,"parent_order_id":null,"linked_order_ids":[],"order_list_id":null,"contingency_type":null,"weight":0.0,"stop":null,"trail":null,"extreme":null,"on_close":false}}}}"#
    )
}

fn cancel_line(id: &str) -> String {
    format!(r#"{{"command":"cancel","order_client_id":"{id}"}}"#)
}

/// The venue read the client asks a new sidecar for (the probe's id).
const READ_THE_VENUE: &str = r#"{"command":"recon","id":0}"#;

fn resting_limit(order_client_id: &str) -> OrderRequest {
    OrderRequest { order_type: OrderType::Limit, price: Some(1.1), ..order(order_client_id) }
}

fn scratch(tag: &str) -> vike_paths::scratch::ScratchDir {
    vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), tag).expect("scratch dir")
}

/// Every command line the fake's launches read, in order (`<log>.wire`).
fn wire(log: &Path) -> Vec<String> {
    std::fs::read_to_string(format!("{}.wire", log.display()))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

/// `event` with every time at or after `since` (one the client stamped with the wall clock) read as [`NOW`].
fn stamped(mut event: Event, since: i64) -> Event {
    let now = |ts: &mut i64| {
        if *ts >= since {
            *ts = NOW;
        }
    };
    match &mut event {
        Event::OrderSubmitted(e) => now(&mut e.timestamp),
        Event::OrderAccepted(e) => now(&mut e.timestamp),
        Event::OrderRejected(e) => now(&mut e.timestamp),
        Event::OrderCanceled(e) => now(&mut e.timestamp),
        Event::OrderModified(e) => now(&mut e.timestamp),
        Event::OrderModifyRejected(e) => now(&mut e.timestamp),
        Event::OrderCancelRejected(e) => now(&mut e.timestamp),
        Event::Fill(e) => now(&mut e.timestamp),
        Event::OrderFilled(e) => {
            now(&mut e.timestamp);
            now(&mut e.fill.timestamp);
        }
        _ => {}
    }
    event
}

/// The next `n` events on the lane (each within 10 s), stamped as [`stamped`] reads them.
fn heard(rx: &mut tokio::sync::mpsc::Receiver<Ingest>, n: usize, since: i64) -> Vec<Event> {
    (0..n)
        .map(|_| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match rx.try_recv() {
                    Ok(ingest) => {
                        if let Some(event) = ingest.venue_event() {
                            break stamped(event.clone(), since);
                        }
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                        assert!(Instant::now() < deadline, "no event within 10 s");
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(closed) => panic!("the lane closed: {closed}"),
                }
            }
        })
        .collect()
}

/// Every event still on the lane.
fn rest(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) -> Vec<Event> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|ingest| ingest.venue_event().cloned())
        .collect()
}

fn submitted(id: &str) -> Event {
    Event::OrderSubmitted(OrderSubmitted { order_client_id: key(id), timestamp: 1 })
}

fn accepted(id: &str, venue_order_id: &str, timestamp: i64) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(id),
        venue_order_id: Some(venue_order_id.into()),
        timestamp,
    })
}

fn canceled(id: &str, timestamp: i64, cause: CancelCause) -> Event {
    Event::OrderCanceled(canceled_record(id, timestamp, cause))
}

/// [`canceled`]'s record, with no `error`.
fn canceled_record(id: &str, timestamp: i64, cause: CancelCause) -> OrderCanceled {
    OrderCanceled { order_client_id: key(id), timestamp, error: None, cause, filled_qty: None }
}

/// A fill of 1000 EURUSD BUY at 1.1, taker, as the fake and the venue read state it.
fn fill(trade_id: &str, id: &str, commission: f64, timestamp: i64) -> FillEvent {
    FillEvent {
        trade_id: vike_model::events::TradeId::new(trade_id).expect("a trade id"),
        order_client_id: key(id),
        venue: vike_model::Venue::Dukascopy,
        symbol: "EURUSD".into(),
        side: 1,
        last_qty: 1000.0,
        last_price: 1.1,
        commission,
        commission_asset: None,
        liquidity_side: LiquiditySide::Taker,
        timestamp,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

fn filled(id: &str, fill: FillEvent, timestamp: i64) -> Event {
    Event::OrderFilled(OrderFilled { order_client_id: key(id), fill, timestamp })
}

fn sidecar_up(client: &ExecutionClientDukascopy, log: &Path) -> bool {
    launches(log).len() == 2 && client.sidecar_state() == VenueLinkState::Up
}

/// **Every command a client sends names its order in these exact bytes, and every answer reaches the node as this exact
/// event**: a market order (accepted, its bare fill, its wrap), a resting stop-loss, a modify of its size and price, a
/// trigger modify of a stop-limit, a cancel; then, on a jar that does not adopt, a stop-loss resting at the sidecar's
/// death (ended in the node's words) and the cancel of it the next sidecar does not know (refused by name, never sent).
#[test]
fn every_command_naming_an_order_is_these_bytes_and_every_answer_this_event() {
    let dir = scratch("vike-duka-wire-pins");
    let log = dir.path().join("launches.txt");
    let since = vike_model::now_ms();
    let (events, mut rx) = event_channel(64);
    let mut client = ExecutionClientDukascopy::spawn_with_restart(
        BRIDGE,
        &["stop-die-once".into(), log.display().to_string()],
        &config(),
        events,
        FAST,
    )
    .expect("ready");
    let stop_limit = OrderRequest {
        order_type: OrderType::StopLimit,
        price: Some(1.12),
        trigger_price: Some(1.115),
        ..order("t1")
    };

    let mut events = Vec::new();
    client.submit(&order("c1"), &table()).unwrap();
    events.extend(heard(&mut rx, 4, since));
    client.submit(&resting_stop("s1"), &table()).unwrap();
    events.extend(heard(&mut rx, 2, since));
    client.modify(&resting_stop("s1"), &table(), Some(2000.0), Some(1.08)).unwrap();
    events.extend(heard(&mut rx, 1, since));
    client
        .modify_trigger(&stop_limit, &table(), None, None, 1.118)
        .expect("a trigger modify is sent");
    events.extend(heard(&mut rx, 1, since));
    client.cancel(key("s1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    events.extend(heard(&mut rx, 1, since));
    client.submit(&resting_stop("s2"), &table()).unwrap();
    events.extend(heard(&mut rx, 2, since));
    // The sidecar dies with `s2` resting.
    client.cancel(key("DIE"), &table(), OrderCancelIntent::Unspecified).unwrap();
    events.extend(heard(&mut rx, 1, since));
    wait_until("the second sidecar to be up", || sidecar_up(&client, &log));
    client.cancel(key("s2"), &table(), OrderCancelIntent::Unspecified).unwrap();
    events.extend(heard(&mut rx, 1, since));
    let wrote = wire(&log);
    client.detach();

    assert_eq!(
        wrote,
        [
            market_submit("c1"),
            stop_submit("s1"),
            r#"{"command":"modify","order_client_id":"s1","new_qty":2000.0,"new_price":1.08,"timestamp":1}"#.into(),
            r#"{"command":"modify","order_client_id":"t1","new_price":1.12,"new_trigger_price":1.118,"timestamp":1}"#.into(),
            cancel_line("s1"),
            stop_submit("s2"),
            cancel_line("DIE"),
        ]
    );
    let c1 = fill("FAKE-1:1", "c1", 0.0, 1);
    assert_eq!(
        events,
        [
            submitted("c1"),
            accepted("c1", "FAKE-1", 1),
            Event::Fill(c1.clone()),
            filled("c1", c1, 1),
            submitted("s1"),
            accepted("s1", "sl:FAKE-1", 1),
            Event::OrderModified(OrderModified {
                order_client_id: key("s1"),
                venue_order_id: Some("FAKE-1".into()),
                new_qty: Some(2000.0),
                new_price: Some(1.08),
                new_trigger_price: None,
                timestamp: NOW,
            }),
            Event::OrderModified(OrderModified {
                order_client_id: key("t1"),
                venue_order_id: Some("FAKE-1".into()),
                new_qty: None,
                new_price: Some(1.12),
                new_trigger_price: Some(1.118),
                timestamp: NOW,
            }),
            canceled("s1", 0, CancelCause::User),
            submitted("s2"),
            accepted("s2", "sl:FAKE-1", 1),
            // The node's guard: its `error` says which (SPEC_NO_TEXT §1.1).
            Event::OrderCanceled(OrderCanceled {
                error: RefusalDukascopyOrder::StopBridgeDied
                    .checked_error()
                    .map(vike_errors::NestedError::new),
                ..canceled_record("s2", NOW, CancelCause::Node)
            }),
            Event::OrderCancelRejected(OrderCancelRejected {
                order_client_id: key("s2"),
                timestamp: NOW,
                error: RefusalDukascopyOrder::StrandedCancel
                    .checked_error()
                    .map(vike_errors::NestedError::new),
            }),
        ]
    );
    assert_eq!(rest(&mut rx), Vec::<Event>::new());
}

/// An adopting client on the fake's `adopt-die-once` venue beside `log`.
fn adopting_client(log: &Path) -> (ExecutionClientDukascopy, tokio::sync::mpsc::Receiver<Ingest>) {
    let (events, rx) = event_channel(64);
    let client = ExecutionClientDukascopy::spawn_with_restart(
        BRIDGE,
        &["adopt-die-once".into(), log.display().to_string()],
        &config(),
        events,
        FAST,
    )
    .expect("ready");
    (client, rx)
}

/// **What a restart sends the next sidecar names each order in these exact bytes**: a protection resting at an adopting
/// sidecar's death is sent again as the very submit it was (its take-over answer is swallowed); a protection whose cancel
/// was in flight is read at the venue first, then taken over and cancelled again; a protection and a market entry the
/// dead sidecar never answered are read at the venue first, then taken over (the protection, accepted by the new
/// sidecar) or booked from the read (the entry: accepted, its fill, its wrap); a resting limit it never answered is
/// accepted from the read with the venue's order id.
#[test]
fn every_restart_form_naming_an_order_is_these_bytes_and_every_answer_this_event() {
    let census = "e1 EURUSD 1 FILLED 1000 1.09 0\n";
    // (what, the census, the book the venue holds, the order, whether the first sidecar answered it, the death's cancel)
    let cases: [(&str, &str, &str, OrderRequest, bool, &str); 5] = [
        ("resting protection", "", "", resting_stop("p1"), true, "DIE"),
        ("cancel in flight", census, "", resting_stop("DIE-p1"), true, "DIE-p1"),
        ("unanswered protection", census, "unanswered\n", resting_stop("unanswered"), false, "DIE"),
        (
            "unanswered entry, filled",
            "unanswered-entry EURUSD 1 FILLED 1000 0 0 1.1 -0.03\n",
            "",
            order("unanswered-entry"),
            false,
            "DIE",
        ),
        (
            "unanswered limit, resting",
            "unanswered-held EURUSD 1 OPENED 0 0 0\n",
            "",
            resting_limit("unanswered-held"),
            false,
            "DIE",
        ),
    ];
    for (what, census, book, request, answered, death) in cases {
        let dir = scratch("vike-duka-wire-pins-restart");
        let log = dir.path().join("launches.txt");
        std::fs::write(format!("{}.adopted", log.display()), census).expect("adopted file");
        if !book.is_empty() {
            std::fs::write(format!("{}.book", log.display()), book).expect("book file");
        }
        let since = vike_model::now_ms();
        let (mut client, mut rx) = adopting_client(&log);
        let id =
            vike_order_sessions::test_support::table().render(request.order_client_id).to_string();

        let mut events = Vec::new();
        client.submit(&request, &table()).unwrap();
        events.extend(heard(&mut rx, if answered { 2 } else { 1 }, since));
        client.cancel(key(death), &table(), OrderCancelIntent::Unspecified).unwrap();
        // What the restart itself says, then (for an order the new sidecar holds) its cancel.
        let (after_the_death, cancel_after) = match what {
            "resting protection" => {
                // Its answer is swallowed: wait for the submit sent again to reach the new sidecar.
                wait_until("the protection sent again", || {
                    sidecar_up(&client, &log) && wire(&log).len() == 3
                });
                (0, true)
            }
            "cancel in flight" => (1, false),
            "unanswered protection" => (1, true),
            "unanswered entry, filled" => (3, false),
            _ => (1, true),
        };
        events.extend(heard(&mut rx, after_the_death, since));
        if cancel_after {
            client.cancel(key(id.as_str()), &table(), OrderCancelIntent::Unspecified).unwrap();
            events.extend(heard(&mut rx, 1, since));
        }
        let wrote = wire(&log);
        client.detach();

        let (wire_want, events_want): (Vec<String>, Vec<Event>) = match what {
            "resting protection" => (
                vec![stop_submit("p1"), cancel_line("DIE"), stop_submit("p1"), cancel_line("p1")],
                vec![
                    submitted("p1"),
                    accepted("p1", "sl:FAKE-1", 1),
                    canceled("p1", 0, CancelCause::User),
                ],
            ),
            "cancel in flight" => (
                vec![
                    stop_submit("DIE-p1"),
                    cancel_line("DIE-p1"),
                    READ_THE_VENUE.into(),
                    stop_submit("DIE-p1"),
                    cancel_line("DIE-p1"),
                ],
                vec![
                    submitted("DIE-p1"),
                    accepted("DIE-p1", "sl:FAKE-1", 1),
                    canceled("DIE-p1", 0, CancelCause::User),
                ],
            ),
            "unanswered protection" => (
                vec![
                    stop_submit("unanswered"),
                    cancel_line("DIE"),
                    READ_THE_VENUE.into(),
                    stop_submit("unanswered"),
                    cancel_line("unanswered"),
                ],
                vec![
                    submitted("unanswered"),
                    accepted("unanswered", "sl:FAKE-1", 1),
                    canceled("unanswered", 0, CancelCause::User),
                ],
            ),
            "unanswered entry, filled" => {
                let booked = fill("FAKE-ORD:1", "unanswered-entry", 0.03, 1);
                (
                    vec![
                        market_submit("unanswered-entry"),
                        cancel_line("DIE"),
                        READ_THE_VENUE.into(),
                    ],
                    vec![
                        submitted("unanswered-entry"),
                        accepted("unanswered-entry", "FAKE-ORD", NOW),
                        Event::Fill(booked.clone()),
                        filled("unanswered-entry", booked, NOW),
                    ],
                )
            }
            _ => (
                vec![
                    limit_submit("unanswered-held"),
                    cancel_line("DIE"),
                    READ_THE_VENUE.into(),
                    cancel_line("unanswered-held"),
                ],
                vec![
                    submitted("unanswered-held"),
                    accepted("unanswered-held", "FAKE-ORD", NOW),
                    canceled("unanswered-held", 0, CancelCause::User),
                ],
            ),
        };
        assert_eq!(wrote, wire_want, "{what}: the lines the client wrote");
        assert_eq!(events, events_want, "{what}: the events the node heard");
        assert_eq!(rest(&mut rx), Vec::<Event>::new(), "{what}: nothing more");
    }
}

/// **The answers JForex leaves open, and the venue read that settles them, are these exact events** (decision 0303):
/// a cancel's and a modify's `unsettled` line read as the shared unknown-outcome answers, then the read that shows each
/// took (the order listed no more; the order resting at the asked price) as `OrderCanceled` and `OrderModified`, and the
/// clean stop's ending of the order still resting.
#[test]
fn the_answers_jforex_leaves_open_and_the_read_that_settles_them_are_these_events() {
    let unknown = "dukascopy: no answer from Dukascopy within 2s (scripted)";
    for verb in ["cancel", "modify"] {
        let dir = scratch("vike-duka-wire-pins-unsettled");
        let body = dir.path().join("venue.json");
        // After a cancel the venue lists the order no more; after a modify it rests at the asked price.
        let orders = if verb == "modify" {
            r#"{"order_id":"11","order_client_id":"lim1","symbol":"EURUSD","side":1,"state":"OPENED","command":"BUYLIMIT","amount":0.0,"requested":1000.0,"price":1.2,"created":1}"#
        } else {
            ""
        };
        std::fs::write(&body, format!(r#"{{"orders":[{orders}],"positions":[]}}"#))
            .expect("the venue file");
        let since = vike_model::now_ms();
        let (events, mut rx) = event_channel(64);
        let mut client = ExecutionClientDukascopy::spawn_with_program(
            BRIDGE,
            &["unsettled".into(), body.display().to_string()],
            &config(),
            events,
        )
        .expect("ready");
        let mut events = Vec::new();
        client.submit(&resting_limit("lim1"), &table()).unwrap();
        events.extend(heard(&mut rx, 2, since));
        if verb == "cancel" {
            client.cancel(key("lim1"), &table(), OrderCancelIntent::Unspecified).unwrap();
        } else {
            client.modify(&resting_limit("lim1"), &table(), None, Some(1.2)).unwrap();
        }
        events.extend(heard(&mut rx, 2, since));
        client.detach();

        // The shared doors write the error alone (no words, no catalog id beside it); these are its words.
        let cancel_unknown = RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: unknown.into() };
        assert_eq!(
            cancel_unknown.to_string(),
            format!(
                "cancel outcome unknown (the venue may have cancelled it; the order stays live until the venue's \
                 word or a read by its order client id ends it): {unknown}"
            )
        );
        let modify_unknown = RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: unknown.into() };
        assert_eq!(
            modify_unknown.to_string(),
            format!(
                "modify outcome unknown (timed out after send; the venue may have applied it): {unknown}"
            )
        );
        let settled = if verb == "cancel" {
            vec![
                Event::OrderCancelRejected(OrderCancelRejected {
                    order_client_id: key("lim1"),
                    timestamp: 0,
                    error: cancel_unknown.checked_error().map(vike_errors::NestedError::new),
                }),
                // The node's read ended it: its `error` says which (SPEC_NO_TEXT §1.1).
                Event::OrderCanceled(OrderCanceled {
                    error: RefusalDukascopyOrder::CancelUnsettledTook
                        .checked_error()
                        .map(vike_errors::NestedError::new),
                    ..canceled_record("lim1", NOW, CancelCause::Node)
                }),
            ]
        } else {
            vec![
                Event::OrderModifyRejected(OrderModifyRejected {
                    order_client_id: key("lim1"),
                    timestamp: NOW,
                    denial: None,
                    error: modify_unknown.checked_error().map(vike_errors::NestedError::new),
                }),
                Event::OrderModified(OrderModified {
                    order_client_id: key("lim1"),
                    venue_order_id: Some("11".into()),
                    new_qty: None,
                    new_price: Some(1.2),
                    new_trigger_price: None,
                    timestamp: NOW,
                }),
            ]
        };
        let mut want = vec![submitted("lim1"), accepted("lim1", "11", 1)];
        want.extend(settled);
        assert_eq!(events, want, "{verb}");
        // The clean stop ends the limit still resting after the modify (the drain's rejection); the cancelled one is over.
        let stopped = heard(&mut rx, usize::from(verb == "modify"), since);
        let stopped_want = if verb == "cancel" {
            vec![]
        } else {
            vec![Event::OrderRejected(OrderRejected {
                order_client_id: key("lim1"),
                timestamp: 0,
                cause: None,
                error: RefusalDukascopyOrder::BridgeDied
                    .checked_error()
                    .map(vike_errors::NestedError::new),
            })]
        };
        assert_eq!(stopped, stopped_want, "{verb}: what the clean stop said");
        assert_eq!(rest(&mut rx), Vec::<Event>::new(), "{verb}: nothing more");
    }
}
