//! An order with a release is held off the venue until its timer; what the row refuses, and the verbs on a held order.

use super::*;

/// **Accept holds, the timer releases.** The order is minted and held: nothing reaches the client or the
/// registry before its release, the HELD list shows it with its release (and never `orders`), and the
/// boundary timer sends it at its release as the plain order it is (no release left on it), REGISTERED then
/// (so a `day` lifetime counts from the release: `created_ms`, the day sweep's anchor) and out of the table.
#[test]
fn an_order_with_a_release_is_held_until_its_timer_and_then_sent_as_a_plain_order() {
    let mut c = core_on(Venue::Deribit, None);
    let mut req = limit("deribit", at(5_000));
    req.time_in_force = TimeInForce::Day;
    let order_client_id = submit(&mut c, req);

    assert!(c.hot.engine.client.submissions.is_empty(), "nothing at the venue yet");
    assert!(c.hot.engine.registry.is_empty(), "and nothing in a registry");
    assert!(c.held_release_number(&order_client_id).is_some());
    assert_eq!(
        said(&c, NoteCoreHeldRelease::Held { order: order_client_id.clone(), at: 5_000 }),
        1,
        "{:?}",
        c.hot.recent
    );
    let views = c.held_release_views();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].order_client_id, key(order_client_id.as_str()));
    assert_eq!(views[0].release, at(5_000), "the HELD row says when it goes");
    assert_eq!((views[0].account, views[0].parent_order_id), (None, None));

    c.drive_due_timers(4_999);
    assert!(c.hot.engine.client.submissions.is_empty(), "not before its release");
    assert_eq!(
        c.rare & !RARE_FLAGS,
        RARE_HELD_RELEASES | RARE_TIMERS,
        "the held order sets its bit, its release timer its own"
    );
    c.drive_due_timers(5_000);
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "released once: {sent:?}");
    assert_eq!(
        (
            vike_order_sessions::test_support::name(sent[0].order_client_id).as_str(),
            sent[0].release
        ),
        (order_client_id.as_str(), None)
    );
    assert_eq!(sent[0].time_in_force, TimeInForce::Day);
    assert!(c.cold.held_releases.is_empty(), "the hold ends with the release");
    assert_eq!(c.rare & !RARE_FLAGS, 0, "and its bit with it");
    let mo = c
        .hot
        .engine
        .registry
        .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
        .expect("registered at the release");
    assert!(mo.created_ms.is_some_and(|t| t >= 5_000), "the day counts from the release: {mo:?}");
    // and so does the paper book's, which reads the stamp (`apply_routed_order`'s, at the release, not the accept's)
    assert_eq!(Some(c.hot.engine.client.submissions[0].timestamp), mo.created_ms);
}

/// **Preflight at accept (decision 0219's shape).** A kind the row cannot rest is refused at ACCEPT, by
/// name, and nothing is held for a release that could never send it; a reduce-only stop on a row that
/// refuses it is refused too, never armed early as the core's own stop.
#[test]
fn what_the_row_refuses_is_refused_at_accept_and_never_held() {
    let mut c = core_on(Venue::Polymarket, None);
    let mut req = limit("polymarket", at(5_000));
    req.order_type = OrderType::StopLimit;
    req.trigger_price = Some(101.0);
    let order_client_id = submit(&mut c, req);
    assert!(c.cold.held_releases.is_empty(), "nothing held");
    assert_eq!(
        c.hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
            .map(|m| m.status),
        Some(OrderStatus::Rejected)
    );
    let trigger =
        vike_venues::PreflightDeny::Trigger { kind: "stop_limit".into(), venue: Venue::Polymarket };
    assert_eq!(rejections(&mut c), [trigger.error_code()], "TRIGGER_UNSUPPORTED");

    let mut stop = limit("polymarket", at(5_000));
    stop.order_type = OrderType::Stop;
    stop.price = None;
    stop.trigger_price = Some(95.0);
    stop.reduce_only = true;
    submit(&mut c, stop);
    assert!(c.cold.held_releases.is_empty(), "the reduce-only stop is not held");
    assert_eq!(
        c.cold.emulated.order_emulation_arms.values().map(|b| b.len()).sum::<usize>(),
        0,
        "nor armed"
    );
}

/// **A paper engine's order is held by the core too** (the paper book persists nothing), and released to
/// the paper client at its time. And the display axis judges a paper engine like any other: only the
/// reduce-only axis is relaxed for paper (decision 0201). On bybit, whose row takes no display size
/// (deribit's and binance's do since their demo drills), a visible size is EMULATED by the core (decision
/// 0275) and never reaches the paper client whole, and a hidden one keeps the row's refusal.
#[test]
fn a_paper_engine_holds_in_the_core_and_its_display_size_is_judged_by_the_row() {
    let mut c = core_on(Venue::Bybit, Some(AccountTier::Paper));
    let order_client_id = submit(&mut c, limit("bybit", at(5_000)));
    assert!(
        c.held_release_number(&order_client_id).is_some()
            && c.hot.engine.client.submissions.is_empty()
    );
    c.drive_due_timers(5_000);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "released to the paper client");

    let mut iceberg = limit("bybit", None);
    iceberg.display_quantity = Some(0.1);
    let emulated = submit(&mut c, iceberg);
    assert!(c.emulated_parent_named(&emulated).is_some(), "the core works it");
    let mut hidden = limit("bybit", None);
    hidden.display_quantity = Some(0.0);
    let refused = submit(&mut c, hidden);
    assert_eq!(
        c.hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(refused.as_str()))
            .map(|m| m.status),
        Some(OrderStatus::Rejected)
    );
    let hidden = vike_venues::PreflightDeny::Attribute {
        attribute: vike_venues::OrderAttribute::Hidden,
        venue: Venue::Bybit,
    };
    let rejected = rejections(&mut c);
    assert_eq!(rejected.iter().filter(|r| **r == hidden.error_code()).count(), 1, "{rejected:?}");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "neither reached the paper client whole");
}

/// **Cancel and modify with no venue call.** A cancel ENDS the held order (no venue cancel; it is
/// registered and takes a terminal `OrderCanceled`, and no `OrderCancelRejected` refuses the operator's cancel:
/// the core holds it); a modify edits it in place, a stated trigger landing on a trigger kind's trigger; a
/// mass-cancel of its venue ends the rest the same way.
#[test]
fn a_held_order_is_cancelled_modified_and_mass_cancelled_without_the_venue() {
    let mut c = core_on(Venue::Deribit, None);
    let a = submit(&mut c, limit("deribit", at(5_000)));
    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Cancel(key(a.as_str())))));
    assert!(!c.held_release_number(&a).is_some());
    assert!(c.hot.engine.client.cancels.is_empty(), "no venue call");
    assert_eq!(
        c.hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(a.as_str()))
            .map(|m| m.status),
        Some(OrderStatus::Canceled)
    );
    assert_eq!(said(&c, NoteCoreHeldRelease::Ended { order: a.clone() }), 1, "{:?}", c.hot.recent);
    assert!(
        refusals_of(&c, a.as_str()).is_empty(),
        "the cancel is refused nowhere: {:?}",
        c.hot.recent
    );

    let mut stop_limit = limit("deribit", at(5_000));
    stop_limit.order_type = OrderType::StopLimit;
    stop_limit.trigger_price = Some(101.0);
    let b = submit(&mut c, stop_limit);
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key(b.as_str()),
            new_qty: Some(2.0),
            new_price: Some(102.0),
            new_trigger_price: Some(103.0),
        },
        NOW,
    );
    let held = &c.held_release_named(&b).expect("held").request;
    assert_eq!((held.qty, held.price, held.trigger_price), (2.0, Some(102.0), Some(103.0)));

    let d = submit(&mut c, limit("deribit", at(6_000)));
    c.apply_intent(
        OrderIntent::MassCancel {
            venue: Some(vike_model::Venue::Deribit),
            symbol: None,
            account: None,
        },
        NOW,
    );
    assert!(c.cold.held_releases.is_empty(), "{d} and {b} dropped");
    for order_client_id in [&b, &d] {
        assert_eq!(
            c.hot
                .engine
                .registry
                .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
                .map(|m| m.status),
            Some(OrderStatus::Canceled)
        );
    }
    c.drive_due_timers(10_000);
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing released after the cancel");
}

/// **A held ADJUSTABLE stop's price is never changed, its size is** (`ADJUSTABLE_MODIFY_REASON`, the words
/// the engine and the paper book refuse it in): a trigger move leaves its terms and says why; a size-only
/// modify moves the size in place. No roster row takes `adjust` yet, so the entry is placed as a restore
/// places it (the table itself).
#[test]
fn a_held_adjustable_stops_price_is_refused_and_its_size_moves() {
    let mut c = core_on(Venue::Deribit, None);
    let mut stop = limit("deribit", at(5_000));
    (stop.order_type, stop.price, stop.trigger_price, stop.side) =
        (OrderType::Stop, None, Some(95.0), -1);
    stop.adjust = Some(vike_model::OrderStopAdjust {
        at: 105.0,
        to: vike_model::OrderStopAdjustTo::Stop { stop: 101.0 },
    });
    let order_client_id = oid("adj");
    stop.order_client_id = vike_order_sessions::test_support::key(order_client_id.as_str());
    let held = vike_journal::OrderHeldRelease {
        route_key: vike_execution::testing::account_key("deribit"),
        request: stop,
    };
    let n = c.numbered(&order_client_id);
    c.cold.held_releases.with(&mut c.rare, |s| s.insert(n, held));
    let modify = |qty, trigger| OrderIntent::Modify {
        order_client_id: key(order_client_id.as_str()),
        new_qty: qty,
        new_price: None,
        new_trigger_price: trigger,
    };
    c.apply_intent(modify(None, Some(96.0)), NOW);
    assert_eq!(
        c.held_release_named(&order_client_id).expect("held").request.trigger_price,
        Some(95.0),
        "the trigger stays"
    );
    let refused = NoteCoreHeldRelease::ModifyRefusedAdjustable { order: order_client_id.clone() };
    assert_eq!(said(&c, refused), 1, "{:?}", c.hot.recent);
    c.apply_intent(modify(Some(3.0), None), NOW);
    assert_eq!(
        c.held_release_named(&order_client_id).expect("held").request.qty,
        3.0,
        "the size moves"
    );
}

/// **A submit that REUSES a held order's order client id is refused as a duplicate, in words**, and the held order
/// stays held: only the journaled `OrderOn` of its release takes it out of the table.
#[test]
fn a_submit_reusing_a_held_order_client_id_is_refused_and_never_releases_it() {
    let mut c = core_on(Venue::Deribit, None);
    let order_client_id = submit(&mut c, limit("deribit", at(5_000)));
    let mut again = limit("deribit", None);
    again.order_client_id = vike_order_sessions::test_support::key(order_client_id.as_str());
    assert!(c.apply_intent(OrderIntent::Submit(Box::new(again)), NOW).is_empty(), "refused");
    assert!(c.held_release_number(&order_client_id).is_some(), "still held");
    assert!(c.hot.engine.client.submissions.is_empty() && c.hot.engine.registry.is_empty());
    let refused =
        vike_model::RefusalOrderClientId::HeldForRelease { order: order_client_id.clone() };
    let said = crate::runtime::test_support::said_times(&c, refused.error_code());
    assert_eq!(said, 1, "{:?}", c.hot.recent);
    c.drive_due_timers(5_000);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "released at its own time, once");
}
