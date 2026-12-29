//! Submit, bracket and OTO/OCO drive tests, including the adversarial hostile-venue twins.

use super::*;
use vike_order_sessions::OrderSessions;

use vike_order_sessions::test_support::key;

#[test]
fn submit_empty_order_client_id_is_minted_nonempty_respected() {
    let mut c = test_core();
    let minted = c.apply_intent(OrderIntent::Submit(market_request("")), 0);
    assert_eq!(minted.len(), 1);
    assert!(!minted[0].is_empty(), "empty order client id must be minted");
    assert_eq!(
        c.hot.engine.client.submissions[0].order_client_id,
        vike_order_sessions::test_support::key(minted[0].as_str())
    );

    let kept = c.apply_intent(OrderIntent::Submit(market_request("mine")), 0);
    assert_eq!(kept, vec!["mine".to_string()]);
    assert_eq!(c.hot.engine.client.submissions[1].order_client_id, key("mine"));
}

#[test]
fn halted_gate_denies_submit_no_client_call() {
    let mut c = test_core();
    c.hot.engine.trading_state = TradingState::Halted;
    c.apply_intent(OrderIntent::Submit(market_request("c1")), 0);
    assert!(
        c.hot.engine.client.submissions.is_empty(),
        "RiskGate veto: nothing reaches the client"
    );
}

#[test]
fn bracket_mints_three_linked_order_client_ids_but_holds_the_exits() {
    // Live-runtime OTO/OCO: a bracket still mints THREE linked order client ids, but only the OTO ENTRY
    // goes live to the venue — its protective stop-loss / take-profit are HELD off the venue
    // (the emulation) until the entry fills, so a naked exit can never trigger first.
    let mut c = test_core();
    let spec = vike_model::OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(spec)), 0);
    assert_eq!(
        order_client_ids.len(),
        3,
        "three order client ids: entry + stop-loss + take-profit"
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "only the OTO entry reaches the venue");
    let venue_entry = &c.hot.engine.client.submissions[0];
    assert_eq!(
        venue_entry.order_client_id,
        vike_order_sessions::test_support::key(order_client_ids[0].as_str())
    );
    // the venue sees a PLAIN order — the OTO/OCO linkage lives in the CORE's book, not the wire
    assert_eq!(venue_entry.contingency_type, None, "the entry reaches the venue link-free");
    assert!(venue_entry.linked_order_ids.is_empty() && venue_entry.parent_order_id.is_none());
    // the entry IS recorded as an active OTO leg in the core's contingency book
    assert!(!c.cold.contingency.is_empty() && !c.book_held_named(&order_client_ids[0]));
    // the two exits are held pending the entry fill, not at the venue
    assert_eq!(c.cold.held_orders.len(), 2, "stop-loss + take-profit held");
    assert_eq!(
        c.rare & !crate::runtime::test_support::RARE_FLAGS,
        RARE_HELD_ORDERS | RARE_CONTINGENCY,
        "held exits set their bit, the book its own"
    );
    assert!(c.held_named(&order_client_ids[1]) && c.held_named(&order_client_ids[2]));
    assert!(c.book_held_named(&order_client_ids[1]) && c.book_held_named(&order_client_ids[2]));
}

// ---- live-runtime OTO/OCO drive (submit-hold + fill-drive) ----

pub(super) fn bracket_spec() -> vike_model::OrderBracket {
    vike_model::OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    }
}

/// Fold the [`OrderAccepted`, `Fill`, `OrderFilled`] sequence for `order_client_id` into the core exactly as
/// a venue delivers a full fill — the `OrderFilled` drives any contingency (`drive_contingency_
/// on_fill`). Same helper shape the mid-expansion fill test uses (`fill_events`).
pub(super) fn feed_full_fill(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &OrderClientId,
    side: i32,
    qty: f64,
    px: f64,
) {
    for event in fill_events(order_client_id, "sim", "BTCUSDT", side, qty, px) {
        c.dispatch(Ingest::Event(event));
    }
}

#[test]
fn oto_entry_fill_releases_both_held_exits() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "only the entry is live pre-fill");
    // OTO: the entry's fill arms + releases both protective exits to the venue.
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0);
    let submitted: Vec<OrderClientId> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect();
    assert!(
        submitted.contains(&stop_loss) && submitted.contains(&take_profit),
        "both exits released: {submitted:?}"
    );
    assert!(c.cold.held_orders.is_empty(), "nothing left held once the parent filled");
    assert_eq!(c.rare & RARE_HELD_ORDERS, 0, "the release cleared the bit");
    assert!(
        !c.book_held_named(&stop_loss) && !c.book_held_named(&take_profit),
        "the released exits are armed (active) in the book"
    );
}

/// **A lowering's numbers are its own orders' alone, whatever its pump folds** (`CoreThread::number_lowered`'s
/// positional rule): a submit whose pump folds a bracket entry's fill, which releases both held exits there, hands
/// back one name and one number, the number its order's. The pump cuts off what a fold numbers inside it
/// (`CoreThread::pump_client_events`), so nothing a fold sends inside it is counted as the outer lowering's.
#[test]
fn a_lowering_whose_pump_releases_held_exits_numbers_its_own_order_alone() {
    let mut c = test_core_with(QueuedEventClient::default(), Vec::new());
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    c.hot.engine.client.pending.extend(fill_events(&ids[0], "sim", "BTCUSDT", 1, 2.0, 100.0));
    let (names, numbers) = c.apply_intent_numbered(
        OrderIntent::Submit(market_request("")),
        0,
        vike_model::OrderCancelIntent::Unspecified,
        EngineRoute::Payload,
    );
    let sent: Vec<OrderClientId> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect();
    assert!(
        sent.len() == 4 && sent.contains(&ids[1]) && sent.contains(&ids[2]),
        "PREMISE: the submit's pump released both exits: {sent:?}"
    );
    assert_eq!((names.len(), numbers.len()), (1, 1), "one order lowered, one number");
    assert_eq!(c.name_of_number(numbers[0]), names[0], "the number is the submit's order");
}

/// **A child the GTD sweep's own cancel pump releases is swept at its date** (the T2 round-3 re-review's M1): the sweep
/// cancels `x` at its deadline, and the pump after that cancel folds the bracket entry's fill, which releases a
/// take-profit dated before the nearest deadline the walk kept (`late`'s). The walk's registry write counts are taken
/// before its cancels, so the next tick walks again and cancels the child at its date, not at `late`'s.
#[test]
fn a_child_released_by_the_gtd_sweeps_own_pump_is_swept_at_its_date() {
    let mut c = test_core_with(QueuedEventClient::default(), Vec::new());
    c.hot.config.clock = Box::new(|| 0_i64);
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, take_profit) = (ids[0].clone(), ids[2].clone());
    let held: Vec<_> = c.cold.held_orders.iter().map(|(id, _)| id).collect();
    for id in held {
        let request = c.cold.held_orders.get_mut(id).expect("held");
        if request.order_client_id == key(take_profit.as_str()) {
            request.time_in_force = vike_model::TimeInForce::Gtd;
            request.gtd_expiry = Some(1_500);
        }
    }
    let events = |id: &OrderClientId| fill_events(id, "sim", "BTCUSDT", 1, 2.0, 100.0);
    for event in events(&entry).into_iter().take(2) {
        c.dispatch(Ingest::Event(event));
    }
    for (id, deadline) in [("x", 1_000), ("late", 5_000)] {
        let request = OrderRequest {
            order_client_id: key(id),
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(90.0),
            time_in_force: vike_model::TimeInForce::Gtd,
            gtd_expiry: Some(deadline),
            ..Default::default()
        };
        c.hot.engine.submit_order(&request, 0, &mut vike_execution::EventBusOutbox::default());
        for event in events(&OrderClientId::from(id)).into_iter().take(2) {
            c.dispatch(Ingest::Event(event));
        }
    }
    c.sweep_gtd_expiry(500);
    assert_eq!(c.cold.gtd_next, 1_000, "x's");
    c.hot.engine.client.pending.extend(events(&entry).into_iter().skip(2));
    c.sweep_gtd_expiry(1_000);
    assert_eq!(c.hot.engine.client.cancels, ["x"]);
    assert!(c.cold.held_orders.is_empty(), "the sweep's pump released the entry's exits");
    c.sweep_gtd_expiry(1_500);
    assert_eq!(c.hot.engine.client.cancels, ["x", take_profit.as_str()], "the child, at its date");
}

/// **A child the client pump releases is born on its OWN engine's form of the core clock** (the T2 round-4 re-review's
/// m1, `CoreThread::core_clock_of`), never on the primary's `now_ms`. The message's clock reads 4 000; a fire lowered on
/// the primary at the bar's open left the primary's `now_ms` at 1 000, and the extra engine's bar step drained its
/// bracket at its close, 5 000 (a source heard ahead of the core's clock). Both entries fill in one pump: the primary's
/// exits are born at the core clock, the extra engine's at its step's close.
#[test]
fn a_child_the_pump_releases_is_born_on_its_own_engines_clock() {
    let mut c = test_core_with(
        QueuedEventClient::default(),
        vec![(1.0, extra_engine(vike_model::Venue::Bybit, "BTCUSDT"))],
    );
    c.hot.config.clock = Box::new(|| 0_i64);
    let bybit = vike_model::OrderBracket { venue: vike_model::Venue::Bybit, ..bracket_spec() };
    let sim = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0)[0].clone();
    let bybit = c.apply_intent(OrderIntent::Bracket(Box::new(bybit)), 0)[0].clone();
    let events = |id: &OrderClientId, venue: &str| fill_events(id, venue, "BTCUSDT", 1, 2.0, 100.0);
    for (id, venue) in [(&sim, "sim"), (&bybit, "bybit")] {
        for event in events(id, venue).into_iter().take(2) {
            c.dispatch(Ingest::Event(event));
        }
    }
    c.stamp_clock_at(4_000);
    c.hot.engine.now_ms = 1_000;
    c.hot.extra_engines[0].1.now_ms = 5_000;
    c.hot.engine.client.pending.extend(events(&sim, "sim").into_iter().skip(2));
    c.hot.extra_engines[0].1.client.pending.extend(events(&bybit, "bybit").into_iter().skip(2));
    c.pump_client();
    let exits =
        |sent: &[OrderRequest]| sent.iter().skip(1).map(|r| r.timestamp).collect::<Vec<_>>();
    assert_eq!(
        exits(&c.hot.engine.client.submissions),
        [4_000, 4_000],
        "the primary's, at the clock"
    );
    assert_eq!(
        exits(&c.hot.extra_engines[0].1.client.submissions),
        [5_000, 5_000],
        "at its step's"
    );
}

/// **A held child is born at its RELEASE** (T2: `drive_contingency_on_fill` stamps it): a bracket placed on a Friday
/// whose entry fills a day later sends its two exits stamped at the fill's dispatch, not at the bracket's birth, so a
/// `day` child would count its day from its release.
#[test]
fn a_released_child_is_stamped_at_its_release_not_its_groups_birth() {
    let placed = 20_651 * vike_model::MS_PER_DAY + 20 * 3_600_000;
    let released = placed + vike_model::MS_PER_DAY;
    let mut c = test_core();
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), placed);
    c.hot.config.clock = Box::new(move || released);
    feed_full_fill(&mut c, &ids[0], 1, 2.0, 100.0);
    let stamps: Vec<i64> = c.hot.engine.client.submissions.iter().map(|r| r.timestamp).collect();
    assert_eq!(
        stamps,
        [placed, released, released],
        "the entry at its birth, each exit at its release"
    );
}

/// **A core that keeps no recent events (a history core) writes no line in a bracket's whole life**, while its book is
/// driven as a live core's: the entry's fill releases both exits, the stop's fill cancels the take-profit. The
/// per-fill and per-order sites ask `keeps_recent` before they format a line and `note` builds none; the same life on a
/// ring of 64 says each step.
#[test]
fn a_ring_of_none_keeps_no_line_of_a_brackets_life() {
    for cap in [0, 64] {
        let mut c = core_with(CoreConfig { recent_events_cap: cap, ..CoreConfig::default() });
        let ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
        let (entry, stop_loss, take_profit) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
        feed_full_fill(&mut c, &entry, 1, 2.0, 100.0);
        feed_full_fill(&mut c, &stop_loss, -1, 2.0, 95.0);
        assert!(
            c.hot.engine.client.cancels.contains(&take_profit.to_string()),
            "cap {cap}: driven"
        );
        assert!(c.cold.contingency.is_empty(), "cap {cap}: the whole group resolved");
        if cap == 0 {
            assert!(c.hot.recent.is_empty(), "no line kept: {:?}", c.hot.recent);
            assert!(c.cold.recent_notes.is_empty(), "no twin kept: {:?}", c.cold.recent_notes);
            assert!(c.cold.group_notes.is_none(), "no group note kept: {:?}", c.cold.group_notes);
        } else {
            let held = NoteCoreOrder::BracketExitHeld { order: stop_loss.clone() };
            assert!(
                said(&c).contains(&held.error_code()),
                "held pending entry fill: {:?}",
                c.hot.recent
            );
            let said = said_notes(
                &c,
                &[
                    NoteCoreContingencyId::OtoReleased.word(),
                    NoteCoreContingencyId::SiblingCanceled.word(),
                ],
            );
            let (parent, filled) = (entry.clone(), stop_loss.clone());
            for note in [
                NoteCoreContingency::OtoReleased {
                    child: stop_loss.clone(),
                    parent: parent.clone(),
                },
                NoteCoreContingency::OtoReleased { child: take_profit.clone(), parent },
                NoteCoreContingency::SiblingCanceled { law: "OCO", sibling: take_profit, filled },
            ] {
                assert!(said.contains(&note.error_code()), "{note:?}: {said:?}");
            }
        }
    }
}

#[test]
fn oco_stop_fill_cancels_the_take_profit() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0); // arms sl + tp
    feed_full_fill(&mut c, &stop_loss, -1, 2.0, 95.0); // OCO direction 1: the stop fills
    assert!(
        c.hot.engine.client.cancels.contains(&take_profit.to_string()),
        "the stop's fill cancels the take-profit"
    );
    assert!(
        !c.hot.engine.client.cancels.contains(&stop_loss.to_string()),
        "the filled leg is never self-canceled"
    );
    assert!(c.cold.contingency.is_empty(), "the whole group resolved");
}

#[test]
fn oco_take_profit_fill_cancels_the_stop() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0); // arms sl + tp
    feed_full_fill(&mut c, &take_profit, -1, 2.0, 110.0); // OCO direction 2: the take-profit fills
    assert!(
        c.hot.engine.client.cancels.contains(&stop_loss.to_string()),
        "the take-profit's fill cancels the stop"
    );
    assert!(c.cold.contingency.is_empty(), "the whole group resolved");
}

/// G7 (the restart-safe-orders audit): after a restart the OCO book can be restored while the engine
/// registry is not, so the sibling of a filled leg is in the book but is no order `cancel_order` can
/// reach. The cancel is then a no-op and the leg may still rest at the venue, so the drive says so
/// (once, naming the sibling). The link leaves the book all the same: nothing consumes a kept link.
#[test]
fn an_oco_sibling_the_registry_does_not_hold_is_named_and_leaves_the_book() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0); // releases both exits: both rest in the registry
    // the restart: the book comes back from the journal, the registry does not
    assert!(
        c.hot
            .engine
            .registry
            .shift_remove(&vike_order_sessions::test_support::key(take_profit.as_str()))
            .is_some(),
        "PREMISE: the take-profit was resting"
    );

    feed_full_fill(&mut c, &stop_loss, -1, 2.0, 95.0); // the stop fills

    assert!(
        !c.hot.engine.client.cancels.contains(&take_profit.to_string()),
        "nothing could be cancelled"
    );
    let id = NoteCoreContingencyId::SiblingNotCancelledNotInRegistry;
    let note = NoteCoreContingency::SiblingNotCancelledNotInRegistry {
        law: "OCO",
        sibling: take_profit,
        filled: stop_loss,
    };
    assert_eq!(
        said_notes(&c, &[id.word()]),
        vec![note.error_code()],
        "named once: {:?}",
        c.hot.recent
    );
    assert!(c.cold.contingency.is_empty(), "the group leaves the book, named or not");
}

/// ...and when the registry DOES hold a row for the sibling but it is terminal (its cancel event not
/// yet folded into the book), the line says "not live", not "not in".
#[test]
fn an_oco_sibling_that_is_terminal_in_the_registry_is_named_as_not_live() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0);
    c.hot
        .engine
        .registry
        .get_mut(&vike_order_sessions::test_support::key(take_profit.as_str()))
        .expect("PREMISE: resting")
        .status = vike_model::OrderStatus::Canceled;

    feed_full_fill(&mut c, &stop_loss, -1, 2.0, 95.0);

    let id = NoteCoreContingencyId::SiblingNotCancelledNotLive;
    let note = NoteCoreContingency::SiblingNotCancelledNotLive {
        law: "OCO",
        sibling: take_profit,
        filled: stop_loss,
    };
    assert_eq!(said_notes(&c, &[id.word()]), vec![note.error_code()], "{:?}", c.hot.recent);
    assert!(c.cold.contingency.is_empty());
}

/// ...but a sibling that already resolved is nothing to orphan and nothing to say: its venue-side
/// terminal cleaned its own book entry first, so the twin's later fill finds the cancel a no-op on a
/// leg the book no longer lists. (Knob OFF keeps the survivor on purpose, so this is routine.)
#[test]
fn an_oco_sibling_that_already_died_is_not_named() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0);
    accept(&mut c, &stop_loss);
    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(stop_loss.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    assert!(!c.book_named(&stop_loss) && c.book_named(&take_profit), "PREMISE");

    feed_full_fill(&mut c, &take_profit, -1, 2.0, 110.0); // the survivor fills; its linked list still names sl

    assert!(c.cold.contingency.is_empty(), "the group resolved");
    let not_cancelled = [
        NoteCoreContingencyId::SiblingNotCancelledNotLive.word(),
        NoteCoreContingencyId::SiblingNotCancelledNotInRegistry.word(),
    ];
    assert!(
        said_notes(&c, &not_cancelled).is_empty(),
        "a dead sibling is not an orphan: {:?}",
        c.hot.recent
    );
}

// ---- ADVERSARIAL: the contingency drive under a HOSTILE venue --------------------------
//
// The threat model and the conventions for this class of test are stated once, in
// `crates/vike-execution/tests/engine/hostile_venue_fold.rs`'s module doc. In short: TLS is verified, so
// this is not a man-in-the-middle — the actor is the VENUE ITSELF, returning well-formed frames
// with fabricated contents.
//
// These are the adversarial twins of the legitimate drive tests directly above. The property is
// narrow and total: an event the ENGINE DROPPED must drive NOTHING. Before the `EventBusFold` verdict
// gated the drive, `contingency_terminal` classified the event ALONE, so the core law "invalid
// transitions are dropped" did not extend to the bracket/OCO/OTO machinery at all.

/// The bare `FillEvent` out of `fill_events` for `order_client_id` — the wrap's embedded copy.
fn bare_fill(
    order_client_id: &OrderClientId,
    side: i32,
    qty: f64,
    px: f64,
) -> vike_model::events::FillEvent {
    fill_events(order_client_id, "sim", "BTCUSDT", side, qty, px)
        .into_iter()
        .find_map(|e| match e {
            Event::Fill(f) => Some(f),
            _ => None,
        })
        .expect("fill_events yields a bare Fill")
}

// ⚠ WHERE THE ASYMMETRY ACTUALLY IS — this is what makes the drive reachable with an order client id the
// FSM refuses, and the first two attempts at these tests were VACUOUS for missing it.
//
// A bracket's protective exits are HELD: `apply_intent` puts them in `held_orders` + the
// contingency book and deliberately never calls `submit_order` for them, so they are NOT in
// `Engine::registry`. That is the gap: the CONTINGENCY BOOK knows those order client ids while the
// ORDER REGISTRY does not. A fabricated terminal naming a held exit is therefore dropped by the
// fold (`events_dropped_order_unknown` moves) AND was still driven by the contingency machinery.
//
// Forging an order client id that exists in NEITHER (`"{tp}-FORGED"`) proves nothing — `on_fill` on an
// unknown order client id is a no-op whether or not the gate is there, so such a test passes with the fix
// reverted. Always mutation-check an adversarial test; a green one may simply be inert.

/// A fabricated `OrderFilled` naming the HELD take-profit. The FSM refuses it (that order client id was
/// never registered), but the contingency book knows it — so before the gate it ran the OCO
/// sibling-cancel and **silently destroyed the held STOP-LOSS**, leaving the bracket with no
/// downside protection to release when the entry eventually fills.
#[test]
fn a_fabricated_fill_on_a_held_exit_does_not_destroy_its_oco_sibling() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (stop_loss, take_profit) = (order_client_ids[1].clone(), order_client_ids[2].clone());
    assert_eq!(c.cold.held_orders.len(), 2, "precondition: both exits held");
    assert!(
        !c.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(take_profit.as_str())),
        "precondition: a held exit is UNREGISTERED"
    );

    c.dispatch(Ingest::Event(Event::OrderFilled(vike_model::events::OrderFilled {
        order_client_id: vike_order_sessions::test_support::key(take_profit.as_str()),
        fill: bare_fill(&take_profit, -1, 2.0, 110.0),
        timestamp: 1,
    })));

    assert!(
        c.hot.engine.events_dropped_order_unknown > 0,
        "the fold must have REFUSED the forged fill"
    );
    assert!(
        c.held_named(&stop_loss),
        "the STOP-LOSS must survive a refused fill — losing it leaves the bracket unprotected"
    );
    assert!(c.held_named(&take_profit), "and the take-profit too");
    assert_eq!(c.cold.held_orders.len(), 2, "the group is untouched");
    assert!(c.book_held_named(&stop_loss) && c.book_held_named(&take_profit), "book untouched");
}

/// The terminal-without-fill half of the same hole: a fabricated `OrderCanceled` naming a held
/// exit ran `drive_contingency_on_terminal`, which drops that leg from the held map AND the
/// book — so the take-profit simply VANISHES and is never released when the entry fills.
#[test]
fn a_fabricated_cancel_on_a_held_exit_does_not_remove_it_from_the_bracket() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());

    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(take_profit.as_str()),
        timestamp: 1,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));

    assert!(
        c.hot.engine.events_dropped_order_unknown > 0,
        "the fold must have REFUSED the forged cancel"
    );
    assert!(c.held_named(&take_profit), "the take-profit must NOT be dropped");
    assert!(c.book_held_named(&take_profit), "and must still be in the book");

    // ...and it is still there to be released when the entry genuinely fills.
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0);
    let submitted: Vec<OrderClientId> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect();
    assert!(submitted.contains(&take_profit), "the take-profit still releases: {submitted:?}");
    assert!(submitted.contains(&stop_loss), "and so does the stop-loss");
}

/// THE MUTATION SENTINEL for the three tests above: a gate that suppressed EVERYTHING would
/// pass all of them and fail only this. An event the engine ACCEPTS must drive exactly what it
/// drove before — the fix is "a dropped event drives nothing", never "drive less".
#[test]
fn an_accepted_terminal_still_drives_the_contingency_exactly_as_before() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());

    // OTO: a REAL entry fill still releases both held exits to the venue.
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0);
    let submitted: Vec<OrderClientId> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id))
        .collect();
    assert!(
        submitted.contains(&stop_loss) && submitted.contains(&take_profit),
        "both released: {submitted:?}"
    );
    assert!(c.cold.held_orders.is_empty(), "nothing left held");

    // OCO: a REAL stop fill still cancels the take-profit.
    feed_full_fill(&mut c, &stop_loss, -1, 2.0, 95.0);
    assert!(
        c.hot.engine.client.cancels.contains(&take_profit.to_string()),
        "the real fill still cancels the sibling"
    );
    assert!(c.cold.contingency.is_empty(), "the group still resolves");
}

#[test]
fn oto_entry_terminating_unfilled_drops_the_held_exits() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let entry = order_client_ids[0].clone();
    assert_eq!(c.cold.held_orders.len(), 2, "sl + tp held");
    // The entry is canceled before it ever fills — its held children can never arm, so the
    // cascade drops them (they were never at the venue, so nothing to cancel there). It has to
    // REACH the venue first: a cancel is only legal on an accepted order (see `accept`).
    accept(&mut c, &entry);
    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(entry.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::User,
        filled_qty: None,
    })));
    assert!(
        c.cold.held_orders.is_empty(),
        "held exits dropped when the parent terminates unfilled"
    );
    assert!(c.cold.contingency.is_empty(), "no orphaned linkage left behind");
}

// ---- an OTO parent that ENDS after a partial fill (decision 0264: what it filled is its full fill) ----

/// A bracket of 3 whose entry fills 1.5 (its `[Submitted, Accepted, Fill, OrderPartiallyFilled]`) before its end.
fn partly_filled_bracket(c: &mut CoreThread<RecordingClient<OrderSessions>>) -> Vec<OrderClientId> {
    let ids = c.apply_intent(
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket { qty: 3.0, ..bracket_spec() })),
        0,
    );
    let mut events = fill_events(&ids[0], "sim", "BTCUSDT", 1, 1.5, 100.0);
    let Some(Event::OrderFilled(f)) = events.pop() else { unreachable!("fill_events ends filled") };
    events.push(Event::OrderPartiallyFilled(vike_model::events::OrderPartiallyFilled {
        order_client_id: f.order_client_id,
        fill: f.fill,
        timestamp: 0,
    }));
    for event in events {
        c.dispatch(Ingest::Event(event));
    }
    assert!(c.held_named(&ids[1]) && c.held_named(&ids[2]), "PREMISE: a partial fill arms nothing");
    ids
}

/// The venue ends `order_client_id`'s rest, as a volume cap does.
fn rest_canceled(order_client_id: &OrderClientId) -> Event {
    Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: key(order_client_id.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::VolumeCap,
        filled_qty: None,
    })
}

/// `(order client id, qty)` of every order the client was sent after the entry.
fn released(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<(OrderClientId, f64)> {
    let sent = c.hot.engine.client.submissions.iter().skip(1);
    sent.map(|r| (vike_order_sessions::test_support::name(r.order_client_id), r.qty)).collect()
}

/// The OTO release and drop notes the ring holds, in a fixed order (the two exits' notes, whichever came first).
fn oto_notes(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<String> {
    let words =
        [NoteCoreContingencyId::OtoReleased.word(), NoteCoreContingencyId::OtoDropped.word()];
    let mut said: Vec<String> = said_notes(c, &words).iter().map(|n| format!("{n:?}")).collect();
    said.sort();
    said
}

/// `note` of each exit `ids[1..]` under the entry `ids[0]`, in [`oto_notes`]' order.
fn each_exit(
    ids: &[OrderClientId],
    note: fn(OrderClientId, OrderClientId) -> NoteCoreContingency,
) -> Vec<String> {
    let mut notes: Vec<String> = ids[1..]
        .iter()
        .map(|child| format!("{:?}", note(child.clone(), ids[0].clone()).error_code()))
        .collect();
    notes.sort();
    notes
}

/// The measurement's row (C1): an entry of 3 fills 1.5 and its rest is cancelled. Its fills are over, so both exits go
/// to the venue at 1.5, the filled part, said as a release: the 1.5 the entry left open has its stop.
#[test]
fn an_entry_that_ends_after_a_partial_fill_arms_its_exits_for_the_filled_part() {
    let mut c = test_core();
    let ids = partly_filled_bracket(&mut c);
    c.dispatch(Ingest::Event(rest_canceled(&ids[0])));
    assert_eq!(
        released(&c),
        vec![(ids[1].clone(), 1.5), (ids[2].clone(), 1.5)],
        "both exits released at the filled 1.5"
    );
    let both = vike_model::events::PositionSide::Both;
    let position = c.hot.engine.position_size_of_key("BTCUSDT".into(), both);
    assert_eq!(position, 1.5, "the stop covers exactly the open position");
    assert!(c.cold.held_orders.is_empty(), "nothing left held");
    let released_by =
        each_exit(&ids, |child, parent| NoteCoreContingency::OtoReleased { child, parent });
    assert_eq!(oto_notes(&c), released_by, "said as releases: {:?}", c.hot.recent);
    assert!(!c.book_named(&ids[0]), "the ended entry leaves the book");
    assert!(!c.book_held_named(&ids[1]) && !c.book_held_named(&ids[2]), "the exits are armed");
}

/// ...and an entry that ends with NOTHING filled drops its exits as it always did, under the old note.
#[test]
fn an_entry_that_ends_with_nothing_filled_drops_its_exits_under_the_old_note() {
    let mut c = test_core();
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    accept(&mut c, &ids[0]);
    c.dispatch(Ingest::Event(rest_canceled(&ids[0])));
    assert!(released(&c).is_empty(), "no exit reaches the venue");
    assert!(c.cold.held_orders.is_empty() && c.cold.contingency.is_empty(), "both exits dropped");
    let dropped_by =
        each_exit(&ids, |child, parent| NoteCoreContingency::OtoDropped { child, parent });
    assert_eq!(oto_notes(&c), dropped_by, "said as drops: {:?}", c.hot.recent);
}

/// **Both fold sites take the one classifier**: the same partial-then-cancel through the venue lane
/// (`Ingest::Event`, `dispatch`) and through a synchronous outbox (`publish_and_drive_outbox`, where an in-process
/// book's terminal lands) releases the same exits at the same size.
#[test]
fn the_venue_lane_and_the_synchronous_outbox_arm_the_same_filled_part() {
    let mut lane = test_core();
    let ids = partly_filled_bracket(&mut lane);
    lane.dispatch(Ingest::Event(rest_canceled(&ids[0])));

    let mut outbox_core = test_core();
    let twin = partly_filled_bracket(&mut outbox_core);
    let outbox =
        vike_execution::EventBusOutbox(std::collections::VecDeque::from([rest_canceled(&twin[0])]));
    outbox_core.publish_and_drive_outbox(0, outbox, 0, &[]);

    let sizes = |c: &CoreThread<RecordingClient<OrderSessions>>| -> Vec<f64> {
        released(c).into_iter().map(|(_, qty)| qty).collect()
    };
    assert_eq!(sizes(&lane), vec![1.5, 1.5], "the venue lane arms the filled part");
    assert_eq!(sizes(&outbox_core), sizes(&lane), "the outbox arms exactly what the lane does");
    assert!(outbox_core.cold.held_orders.is_empty() && !outbox_core.book_named(&twin[0]));
}

#[test]
fn plain_order_is_inert_no_contingency_state_or_cancels() {
    let mut c = test_core();
    // a link-free order: submitted straight through, nothing enters the contingency book.
    let order_client_ids = c.apply_intent(OrderIntent::Submit(market_request("p1")), 0);
    assert_eq!(order_client_ids, vec!["p1".to_string()]);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "plain order goes live immediately");
    assert!(c.cold.contingency.is_empty() && c.cold.held_orders.is_empty(), "no contingency state");
    // its fill drives nothing (the byte-identical no-bracket path).
    feed_full_fill(&mut c, &oid("p1"), 1, 1.0, 100.0);
    assert!(c.hot.engine.client.cancels.is_empty(), "a plain fill cancels nothing");
    assert!(c.cold.contingency.is_empty());
}

#[test]
fn denied_bracket_entry_drops_its_held_exits_not_orphans_them() {
    // The CRITICAL leak: a bracket entry vetoed by the RiskGate (synchronous `OrderDenied`)
    // must cascade-drop its held exits. Before the fix they were orphaned forever — never armed
    // (no fill ever comes), never removed, re-captured in every Snapshot.
    let mut c = test_core();
    c.hot.engine.trading_state = TradingState::Halted; // the RiskGate vetoes every new order
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    assert_eq!(order_client_ids.len(), 3, "order client ids are still minted+returned");
    assert!(c.hot.engine.client.submissions.is_empty(), "Halted: nothing reaches the venue");
    assert!(
        c.cold.held_orders.is_empty(),
        "the denied entry's held exits are DROPPED, not orphaned"
    );
    assert!(c.cold.contingency.is_empty(), "no orphaned contingency linkage survives the denial");
}

#[test]
fn cancel_a_held_bracket_exit_drops_it_and_never_hits_the_venue() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (stop_loss, take_profit) = (order_client_ids[1].clone(), order_client_ids[2].clone());
    assert_eq!(c.cold.held_orders.len(), 2);
    c.apply_intent(OrderIntent::Cancel(key(stop_loss.as_str())), 0);
    assert!(
        !c.held_named(&stop_loss) && !c.book_named(&stop_loss),
        "the canceled held exit is gone from both the held map and the book"
    );
    assert!(c.held_named(&take_profit), "its sibling stays held");
    assert!(c.hot.engine.client.cancels.is_empty(), "a held cancel never reaches the venue");
}

#[test]
fn modify_a_held_bracket_exit_updates_the_terms_it_is_released_with() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, take_profit) = (order_client_ids[0].clone(), order_client_ids[2].clone());
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key(take_profit.as_str()),
            new_qty: Some(5.0),
            new_price: Some(115.0),
            new_trigger_price: None,
        },
        0,
    );
    let held = c.held_leg_named(&take_profit).expect("still held");
    assert_eq!(held.qty, 5.0);
    assert_eq!(held.price, Some(115.0));
    // and those updated terms are exactly what get released to the venue when the entry fills
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0);
    let released = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .find(|r| r.order_client_id == vike_order_sessions::test_support::key(take_profit.as_str()))
        .expect("the take-profit was released");
    assert_eq!(released.qty, 5.0, "the release carries the modified qty");
    assert_eq!(released.price, Some(115.0), "and the modified price");
}

#[test]
fn a_released_exit_dying_unfilled_keeps_the_surviving_sibling() {
    // KNOB OFF (the default): a protective exit that dies unfilled (venue reject/cancel/expire)
    // cleans its OWN stale book entry, but the surviving OCO sibling is KEPT — a position that
    // just lost one protective leg should retain whatever protection it still has. This is the
    // inert default of `CoreConfig::oco_cancel_sibling_on_dead_exit` (`test_core` builds a
    // default config); the knob-ON twin below flips it.
    let mut c = test_core();
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0); // arms + releases sl + tp
    accept(&mut c, &stop_loss); // the released stop-loss reaches the venue and rests there
    // the venue cancels the released stop-loss without it ever filling
    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(stop_loss.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    assert!(!c.book_named(&stop_loss), "the dead exit's own book entry is cleaned");
    assert!(c.book_named(&take_profit), "the surviving take-profit is KEPT (protection stays)");
    assert!(
        !c.hot.engine.client.cancels.contains(&take_profit.to_string()),
        "the sibling is NOT auto-canceled"
    );
}

#[test]
fn a_released_exit_dying_unfilled_cancels_the_sibling_when_the_knob_is_on() {
    // KNOB ON (`CoreConfig::oco_cancel_sibling_on_dead_exit = true`): the same dead released
    // stop-loss now ALSO cancels its surviving OCO take-profit AND cleans its book entry — the
    // fully-flat-book deployment choice. Everything up to the death is identical to the OFF
    // twin above; only the sibling's fate differs.
    let mut c =
        core_with(CoreConfig { oco_cancel_sibling_on_dead_exit: true, ..Default::default() });
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let (entry, stop_loss, take_profit) =
        (order_client_ids[0].clone(), order_client_ids[1].clone(), order_client_ids[2].clone());
    feed_full_fill(&mut c, &entry, 1, 2.0, 100.0); // arms + releases sl + tp to the venue
    accept(&mut c, &stop_loss); // the released stop-loss reaches the venue and rests there
    // the venue cancels the released stop-loss without it ever filling
    c.dispatch(Ingest::Event(Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(stop_loss.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    assert!(!c.book_named(&stop_loss), "the dead exit's own book entry is cleaned");
    assert!(
        !c.book_named(&take_profit),
        "knob ON: the surviving take-profit is CANCELED and cleaned from the book"
    );
    assert!(
        c.hot.engine.client.cancels.contains(&take_profit.to_string()),
        "knob ON: the surviving OCO sibling is canceled at the venue"
    );
    assert!(c.cold.contingency.is_empty(), "the whole group resolved — the book is left flat");
}
