//! Batch routing: a refused or unroutable leg of a submit batch, and a cancel batch across engines.

use super::*;
use vike_order_sessions::OrderSessions;

/// SubmitBatch on a SINGLE-ENGINE core: a refused leg terminalizes locally while the healthy
/// legs proceed.
///
/// ⚠ **This one is also a byte-identity witness for the `all_primary` narrowing**, and it is
/// worth saying because the doc line used to read "single-engine PATH" and that is no longer
/// which path it takes. The `polymarket` leg names a venue this core runs no engine for, so
/// `route_of_venue` answers `None`: under the old `unwrap_or(0) == 0` the batch was `all_primary` and
/// went to engine 0's `submit_order_batch`; under `== Some(0)` it is not, and both legs
/// re-enter the single-submit arm. Every assertion below is unchanged, because the arm they
/// land in resolves the same engine (`unwrap_or(0)`, §4.2's decided `N = 0` cell) and runs the
/// same `capabilities_venue(routed, …)` preflight that refused the leg here.
#[test]
fn submit_batch_refuses_only_the_unsupported_leg() {
    let mut c = test_core();
    let good = *market_request("b-good");
    let bad = *venue_request("polymarket", "stop", vike_model::TimeInForce::Gtc);
    c.apply_intent(OrderIntent::SubmitBatch(vec![good, bad]), 0);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "only the healthy leg reaches the client");
    assert_eq!(c.hot.engine.client.submissions[0].order_client_id, key("b-good"));
    let mo = c.hot.engine.registry.get(&key("pf-polymarket-stop")).expect("refused leg registered");
    assert_eq!(mo.status, vike_model::OrderStatus::Rejected);
}

/// SubmitBatch's OWN capability preflight — the per-leg filter inside the batch arm of
/// `crates/vike-core/src/runtime/cold/submit.rs`'s `lower_submit_batch`, which runs only when
/// every leg resolves engine 0. The test above no longer reaches it (its refused leg names a venue
/// this core runs no engine for, so every leg re-enters the single-submit arm and is preflighted
/// THERE), and with `test_core`'s primary on the non-roster `sim` id no batch could. So the primary
/// engine here IS a roster venue: both legs name it, both resolve engine 0 unambiguously, and the
/// refusal has to come from the batch arm's own filter.
#[test]
fn an_all_primary_batch_refuses_its_unsupported_leg_inside_the_batch_arm() {
    let polymarket = engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default());
    let mut c = core_of(polymarket, Vec::new(), CoreConfig::default());
    assert_eq!(
        c.route_of_venue(EngineRoute::Payload, Venue::Polymarket),
        Some(0),
        "precondition: every leg resolves engine 0"
    );
    assert!(
        c.ambiguous_accounts(EngineRoute::Payload, vike_model::Venue::Polymarket).is_none(),
        "precondition: …unambiguously, so the batch arm takes the whole batch"
    );

    let good = *venue_request("polymarket", "limit", vike_model::TimeInForce::Gtc);
    let bad = *venue_request("polymarket", "stop", vike_model::TimeInForce::Gtc);
    let order_client_ids = c.apply_intent(OrderIntent::SubmitBatch(vec![good, bad]), 0);

    assert_eq!(
        order_client_ids,
        vec!["pf-polymarket-limit".to_string(), "pf-polymarket-stop".to_string()],
        "both legs are named, the refused one included"
    );
    let sent: Vec<String> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
        .collect();
    assert_eq!(sent, vec!["pf-polymarket-limit"], "only the supported leg reaches the client");
    let mo = c
        .hot
        .engine
        .registry
        .get(&key("pf-polymarket-stop"))
        .expect("the refused leg is registered");
    assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "and terminal");
    assert!(
        rejections(&mut c).contains(&trigger_refused("stop", "polymarket")),
        "machine-readable reason surfaced: {:?}",
        c.hot.recent
    );
}

/// An UNROUTABLE leg — a venue no engine of this core claims, so `route_of_venue` answers `None`. The user's
/// venue, which no bridge trades, so the capability preflight has nothing to say about it; the only thing under
/// test here is the ROUTING.
fn unroutable_request(order_client_id: &str) -> OrderRequest {
    let mut r = *market_request(order_client_id);
    r.venue = vike_model::Venue::User;
    r
}

/// ⚠ **A BATCH CARRYING ONE UNROUTABLE LEG ROUTES EVERY LEG BACK THROUGH THE PER-LEG ARM**,
/// instead of taking the primary engine's single batch submit.
///
/// The twin, one row down §4.2's table, of `mount_account_tests`'
/// `an_ambiguous_batch_leg_is_refused_while_its_unambiguous_sibling_is_submitted`.
/// `all_primary` asks whether every leg resolves engine 0, and `unwrap_or(0) == 0` answered
/// `true` for a leg that resolved
/// NOTHING — so a batch containing one could skip the single-submit arm entirely, which is
/// where the contingency book, the refusals and the per-leg lowering live. `== Some(0)` is the
/// fix, and this is what pins it.
///
/// **The probe is the CONTINGENCY HOLD, deliberately, because the destination is not a
/// discriminator.** §4.2's `N = 0` cell is a decision rather than an oversight
/// (`CoreThread::ambiguous_accounts`' own doc), so the per-leg arm still lands an unroutable leg
/// on engine 0 — exactly where the batch arm would have put it. What the batch arm does NOT do
/// is enter `has_contingency_links`: it would have sent a HELD OTO child straight to the venue.
/// So a linked sibling riding along is the one leg whose treatment says which arm ran, and its
/// hold is the evidence that every leg took the per-leg path.
#[test]
fn a_batch_with_an_unroutable_leg_routes_every_leg_through_the_per_leg_arm() {
    let mut c = test_core();
    let order_client_ids = c.apply_intent(
        OrderIntent::SubmitBatch(vec![
            held_child_request("b-child"),
            unroutable_request("b-nowhere"),
        ]),
        0,
    );

    assert_eq!(
        order_client_ids,
        vec!["b-child".to_string(), "b-nowhere".to_string()],
        "both legs named"
    );
    assert!(
        c.held_named(oid("b-child")),
        "the OTO child is HELD — only the per-leg arm holds one, so the batch arm was skipped"
    );
    assert!(c.book_held_named(oid("b-child")), "…and the book agrees it is not armed");
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "so exactly ONE leg reached the client: {:?}",
        c.hot.engine.client.submissions
    );
    assert_eq!(
        c.hot.engine.client.submissions[0].order_client_id,
        key("b-nowhere"),
        "and it is the unroutable one, NOT the held child"
    );
}

/// ⚠ **…AND THE UNROUTABLE LEG STILL LANDS ON ENGINE 0** — the path moved, the destination did
/// not.
///
/// §4.2's `N = 0` cell keeps `unwrap_or(0)` and does NOT refuse; that is written down on
/// `CoreThread::ambiguous_accounts` and this narrowing may not change it. The core here is a
/// CROSS-VENUE single-account-per-venue one (`multi_account` is `false`), which is the shape
/// the `all_primary` predicate exists for in the first place: every leg still lands on the
/// primary book, in order, and the second venue's engine is never touched.
///
/// ⚠ What DID move is the CALL SHAPE, and it is the accepted cost rather than a claim of
/// byte-identity: the two legs now reach that book through two `ExecutionClient::submit` calls
/// instead of one `submit_batch`. That is exactly what the mixed-venue path has always cost,
/// and this double records neither shape (its `submit_batch` is the trait default, which fans
/// out to `submit`), so this test pins the DESTINATION — it passes against the old predicate
/// too, deliberately. Its sibling above,
/// `a_batch_with_an_unroutable_leg_routes_every_leg_through_the_per_leg_arm`, is the one that
/// does not.
#[test]
fn an_unroutable_batch_leg_still_lands_on_engine_zero() {
    let bybit = engine_on(Venue::Bybit, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let mut c = test_core_with(RecordingClient::<OrderSessions>::default(), vec![(1.0, bybit)]);
    assert!(c.rare & RARE_MULTI_ACCOUNT == 0, "one account per venue — the single-account shape");

    c.apply_intent(
        OrderIntent::SubmitBatch(vec![*market_request("b-own"), unroutable_request("b-nowhere")]),
        0,
    );

    let sent: Vec<String> = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::name(r.order_client_id).to_string())
        .collect();
    assert_eq!(sent, vec!["b-own", "b-nowhere"], "both legs on the primary book, in order");
    assert!(
        c.hot.extra_engines[0].1.client.submissions.is_empty(),
        "and the other venue's engine was never touched"
    );
}

// ── CancelBatch ───────────────────────────────────────────────────────────────────────────

/// `CancelBatch` on a MULTI-ENGINE core splits the batch by the engine each order client id was routed to
/// (`order_client_id_venue`) and hands each engine its own batch. That half of the arm in
/// `crates/vike-core/src/runtime/hot/routed.rs`'s `apply_intent_routed` was reached by no test:
/// `crates/vike-core/tests/runtime_smoke/dispatch_lanes.rs`'s
/// `command_batch_submit_then_cancel_batch` runs one engine.
#[test]
fn a_cancel_batch_on_a_multi_engine_core_cancels_each_order_on_its_own_engine() {
    let bin = engine_on(Venue::User, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let mut c = test_core_with(RecordingClient::<OrderSessions>::default(), vec![(1.0, bin)]);
    c.apply_intent(OrderIntent::Submit(market_request("on-sim")), 0);
    let mut on_bin = *market_request("on-bin");
    on_bin.venue = vike_model::Venue::User;
    c.apply_intent(OrderIntent::Submit(Box::new(on_bin)), 0);
    assert_eq!(
        c.row_of_name(&oid("on-bin")),
        Some(1),
        "precondition: on-bin was routed to engine 1"
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "precondition: on-sim rests on engine 0");
    assert_eq!(
        c.hot.extra_engines[0].1.client.submissions.len(),
        1,
        "precondition: on-bin rests on engine 1"
    );

    c.apply_intent(OrderIntent::CancelBatch(vec![key("on-sim"), key("on-bin")]), 0);

    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["on-sim".to_string()],
        "engine 0 cancels its own order and only that"
    );
    assert_eq!(
        c.hot.extra_engines[0].1.client.cancels,
        vec!["on-bin".to_string()],
        "engine 1 cancels the order routed to it — a batch sent whole to engine 0 would skip it there"
    );
}

/// `CancelBatch` takes HELD exits out of the batch before the venue sees it: a held OTO child is
/// not at the venue and has no registered order, so the engine's batch cancel would skip it in
/// silence and leave it held. It is dropped off the book instead (`cancel_held`), while the live
/// order in the same batch goes to the venue. The single-order-client-id twin is
/// `crates/vike-core/src/runtime/tests/apply/bracket_contingency.rs`'s
/// `cancel_a_held_bracket_exit_drops_it_and_never_hits_the_venue`; no test sent a batch.
#[test]
fn a_cancel_batch_drops_a_held_exit_off_the_book_and_sends_only_the_live_order() {
    let mut c = test_core();
    c.apply_intent(OrderIntent::Submit(Box::new(held_child_request("held-1"))), 0);
    c.apply_intent(OrderIntent::Submit(market_request("live-1")), 0);
    assert!(c.held_named(oid("held-1")), "precondition: held-1 is held off the venue");
    assert!(
        !c.hot.engine.registry.contains_key(&key("held-1")),
        "precondition: …with no registered order"
    );

    c.apply_intent(OrderIntent::CancelBatch(vec![key("held-1"), key("live-1")]), 0);

    assert!(
        !c.held_named(oid("held-1")) && !c.book_named(oid("held-1")),
        "the held exit left the held map and the book"
    );
    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["live-1".to_string()],
        "only the live order reached the venue"
    );
}
