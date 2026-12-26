//! The bound: an unchanged divergence holds ONE row across passes; confirm and the invariant.

use super::*;

// -------------------------------------------------------------------------------------------
// THE PREMISE — without this, every assertion below could pass vacuously.
// -------------------------------------------------------------------------------------------

/// The divergence under test really is the UN-KEYED shape whose rows used to accumulate, and its
/// proposed events really do churn every pass. If `vike_execution` ever gives `PositionOnlyExternal` a
/// `dedup_key`, or stops baking the pass clock into its legs, this test says so instead of letting
/// the bound tests below start proving nothing.
#[test]
fn the_divergence_under_test_is_unkeyed_and_its_payload_churns_every_pass() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    assert_eq!(
        c.cold.reconcile_alerts.len(),
        1,
        "held, not folded — the precondition for everything below"
    );
    let (_, first) = c.cold.reconcile_alerts.first().expect("one row");
    assert_eq!(first.kind, ReconcileDivergenceKind::PositionOnlyExternal);
    // UN-KEYED, asserted on what the STORED row can actually show. The dedup key does not travel
    // onto `ReconcileHeldAlert`, so the original line established this through the detail STRING — true
    // then, because the alert path fell into a `format!("{:?}", d.kind())` fallback. That fallback
    // is gone (`Divergence::describe`), and the observable that replaces it is the identity's own
    // `instance`: for a KEYED alert it IS the key; for an un-keyed one it is derived from the
    // churn-free `identity_detail` plus legs.
    assert!(
        first.identity.instance.contains(SYMBOL),
        "un-keyed: the instance is derived, not a bare key: {}",
        first.identity.instance
    );
    // ⚠ AND THE IDENTITY CARRIES NO QUANTITY. This is the line that would have caught the hazard
    // `Divergence::describe` introduced: a detail carrying `qty=`/`average_price=` becomes the identity of
    // an un-keyed alert, so a drifting position turns into a NEW row every pass — the 60-rows-an-hour,
    // ~1,560-a-day bug this whole file exists to prevent. The fixture holds qty constant, so nothing
    // else here would have noticed.
    assert!(
        !first.identity.instance.contains("qty="),
        "the identity must carry no quantity: {}",
        first.identity.instance
    );
    assert!(
        first.detail.contains(SYMBOL),
        "...and the detail names the instrument, so a held row is actionable: {}",
        first.detail
    );
    let before = first.proposed_events.clone();
    assert!(!before.is_empty(), "the alert proposes events an operator can confirm");

    c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000 + PASS_MS)]));
    let (_, after) = c.cold.reconcile_alerts.first().expect("still one row");
    assert_ne!(
        before, after.proposed_events,
        "the payload MUST churn pass to pass — that churn is why the identity excludes ts/trade_id"
    );
}

// -------------------------------------------------------------------------------------------
// THE BOUND — the money test.
// -------------------------------------------------------------------------------------------

/// 60 passes (an hour at the default interval) of ONE unchanged external position leave ONE row,
/// under ONE confirm id. Before this change that was 60 rows and 60 ids; on the CI box it was ~1,560 a
/// day.
#[test]
fn an_unchanged_unkeyed_divergence_holds_exactly_one_row_across_many_passes() {
    let mut c = core();
    c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000)])); // the first sighting holds nothing
    for p in 0..60 {
        c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000 + p * PASS_MS)]));
        assert_eq!(c.cold.reconcile_alerts.len(), 1, "pass {p}: the store must not grow");
    }
    let (&id, row) = c.cold.reconcile_alerts.first().expect("one row");
    assert_eq!(
        id,
        row.identity.confirm_id(),
        "…and its id is its identity's digest, pass after pass"
    );
}

/// The ring is not where the repetition moved to. A refresh whose only difference is the churned
/// payload writes NO note — otherwise the per-minute noise this batch removes from the log would
/// reappear in the bounded recent-events ring and flush real events out of it.
#[test]
fn a_recurring_pass_adds_no_ring_notes() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let after_first = reconcile_notes(&c);
    assert_eq!(after_first, 1, "the RAISE is worth exactly one note");
    for p in 1..30 {
        c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000 + p * PASS_MS)]));
    }
    assert_eq!(reconcile_notes(&c), after_first, "29 more passes, no more notes");
}

/// The refreshed row carries the LATEST view of the divergence, not the one from the pass that
/// raised it — a confirm minutes later must fold fresh events, which is the whole reason the
/// payload is refreshed unconditionally while the NOTE is not.
#[test]
fn the_surviving_row_is_refreshed_with_the_latest_payload() {
    let mut c = core();
    c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000)]));
    c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000 + 40 * PASS_MS)]));
    let (_, row) = c.cold.reconcile_alerts.first().expect("one row");
    let latest_timestamp = row
        .proposed_events
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(f.timestamp),
            _ => None,
        })
        .max()
        .expect("a synthesized leg");
    assert_eq!(latest_timestamp, 1_000 + 40 * PASS_MS, "the row holds the LATEST pass's events");
}

// -------------------------------------------------------------------------------------------
// …AND A GENUINELY NEW DIVERGENCE STILL GETS ITS OWN ROW.
// -------------------------------------------------------------------------------------------

/// The shape the collapse must never swallow: two same-kind, same-venue divergences differing only
/// in symbol. Both `detail`s are the bare kind name, so only the instrument legs tell them apart.
#[test]
fn a_second_symbol_gets_its_own_row_and_its_own_confirm_id() {
    let mut c = core();
    for p in 0..5 {
        c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000 + p * PASS_MS)]));
    }
    assert_eq!(c.cold.reconcile_alerts.len(), 1);

    for p in 5..10 {
        let ts = 1_000 + p * PASS_MS;
        c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, ts), position("ETHUSDT", 3.0, ts)]));
    }
    assert_eq!(
        c.cold.reconcile_alerts.len(),
        2,
        "the newcomer gets its OWN row, not a refresh of the first"
    );
    let ids = alert_ids(&c);
    assert_ne!(ids[0], ids[1], "…and its own confirm id");
}

/// A changed position SIZE is a different divergence, so it lands as its own row (its own id)
/// rather than silently overwriting the one an operator may already be looking at - and the 0.5
/// row, which the position-carrying pass covered and no longer raises, is cleared.
#[test]
fn a_changed_size_is_a_new_row_and_the_old_one_is_cleared() {
    let mut c = core();
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let old = alert_ids(&c)[0];
    c.reconcile_reports(pass(vec![position(SYMBOL, 0.9, 1_000 + PASS_MS)]));
    let now = alert_ids(&c);
    assert_eq!(now.len(), 1, "0.9 is raised; the stale 0.5 row is gone");
    assert_ne!(now[0], old, "0.5 and 0.9 are different divergences with different ids");
}

// -------------------------------------------------------------------------------------------
// CONFIRM — the surface the collapse changes.
// -------------------------------------------------------------------------------------------

/// ⚠ THE SEMANTIC CHANGE, pinned. After 20 passes there is ONE row, and ONE `ConfirmReconcile`
/// resolves the divergence completely — where before it took 20 confirms, 19 of which would have
/// re-folded stale snapshots of the SAME external position (each synthesizing its own leg, so the
/// book would have booked the position 20 times over). The single confirm folds the position once.
#[test]
fn one_confirm_resolves_a_divergence_that_previously_needed_one_per_pass() {
    let mut c = core();
    for p in 0..20 {
        c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, 1_000 + p * PASS_MS)]));
    }
    assert_eq!(c.cold.reconcile_alerts.len(), 1, "20 passes, one row");
    assert_eq!(held_quantity(&c, SYMBOL), 0.0, "nothing folds before the confirm");

    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(id);

    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "the confirm folds the external position ONCE");
    assert!(
        c.cold.reconcile_alerts.is_empty(),
        "…and the store is empty, with nothing left to re-confirm"
    );
}

/// A confirm that does NOT resolve the divergence re-raises a row AND re-announces —
/// `confirm_reconcile` forgets the same identity the row was stored under, so the two can never fall
/// out of step and an operator cannot act, see nothing, and be left believing it took.
///
/// The divergence used is `OrphanLocalPosition`, whose confirm DROPS the local row
/// (`CoreThread::confirm_reconcile`) only while the engine still holds the qty the pass saw. Here a
/// "strategy fill" moves it between the pass and the confirm, so the confirm is guaranteed not to
/// resolve the divergence. That is the premise, and it is asserted rather than assumed.
#[test]
fn a_confirm_that_does_not_resolve_it_re_raises_a_fresh_row() {
    let mut c = core();
    // Give the local book a position, by confirming an external one the venue really reported.
    hold(&mut c, pass(vec![position(SYMBOL, 0.5, 1_000)]));
    let (&id, _) = c.cold.reconcile_alerts.first().expect("one row");
    c.confirm_reconcile(id);
    assert_eq!(held_quantity(&c, SYMBOL), 0.5, "local now holds it");
    assert!(c.cold.reconcile_alerts.is_empty());

    // Now the venue reports a DIFFERENT symbol only, so local's BTC has no venue row to compare
    // against: `OrphanLocalPosition`, held and event-free.
    let ts = 1_000 + PASS_MS;
    hold(&mut c, pass(vec![position("ETHUSDT", 3.0, ts)]));
    let (&orphan, row) = c
        .cold
        .reconcile_alerts
        .iter()
        .find(|(_, h)| h.kind == ReconcileDivergenceKind::OrphanLocalPosition)
        .expect("the local BTC position is now orphaned");
    assert!(row.proposed_events.is_empty(), "PREMISE: it carries no events to fold");

    // The book moves after the pass (a strategy fill): the row now describes a book that is gone.
    set_local_quantity(&mut c, SYMBOL, 0.7);
    c.confirm_reconcile(orphan);
    assert_eq!(held_quantity(&c, SYMBOL), 0.7, "…and indeed it dropped nothing — still orphaned");
    assert_eq!(
        c.cold
            .reconcile_announce
            .held(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
        c.cold.reconcile_alerts.len(),
        "the identity was forgotten in step with its row"
    );

    // The next pass still finds it, so it must be re-raised AND re-announced.
    let ts = 1_000 + 2 * PASS_MS;
    c.reconcile_reports(pass(vec![position("ETHUSDT", 3.0, ts)]));
    assert!(
        c.cold
            .reconcile_alerts
            .values()
            .any(|h| h.kind == ReconcileDivergenceKind::OrphanLocalPosition),
        "re-raised, not swallowed"
    );
    assert_eq!(
        c.cold
            .reconcile_announce
            .held(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
        c.cold.reconcile_alerts.len(),
        "…and re-announced"
    );
}

// -------------------------------------------------------------------------------------------
// THE INVARIANT — the store and the summary count the same thing.
// -------------------------------------------------------------------------------------------

/// One identity, one row: the periodic summary's backlog count and the store size AGREE for a set
/// the venue keeps reporting. Before the collapse the summary said 2 while the store held hundreds,
/// which is precisely how the leak stayed invisible once the per-pass WARN was silenced.
#[test]
fn the_store_size_and_the_announcer_count_agree() {
    let mut c = core();
    for p in 0..40 {
        let ts = 1_000 + p * PASS_MS;
        c.reconcile_reports(pass(vec![position(SYMBOL, 0.5, ts), position("ETHUSDT", 3.0, ts)]));
        assert_eq!(
            c.cold.reconcile_alerts.len(),
            c.cold
                .reconcile_announce
                .held(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
            "pass {p}: the store and the backlog count must not diverge"
        );
    }
    assert_eq!(c.cold.reconcile_alerts.len(), 2, "two divergences, two rows, forty passes");
}

/// ⚠ The ONE place they deliberately disagree, pinned so it is a decision rather than a surprise:
/// a divergence the venue STOPS reporting is dropped by the announcer (it is no longer held) but
/// its ROW SURVIVES for the operator.
///
/// Evicting it would bound the store harder and was rejected: `MissingFill`'s proposed events stay
/// valid after the fill ages out of the reconcile LOOKBACK WINDOW, and the venue silently ceasing
/// to report it is exactly what that ageing looks like from here — so eviction-on-clear would
/// destroy the operator's only route to booking a fill that really happened. The store is bounded
/// by distinct divergence IDENTITIES; that is the bound this change buys.
///
/// The row here is that missed fill. A position row is judged by the venue's report instead: one the venue no longer
/// holds goes at the empty pass (`CoreThread::prune_gone_position_rows`: its confirm would book a position the
/// venue does not have).
#[test]
fn a_divergence_the_venue_stops_reporting_keeps_its_row_for_the_operator() {
    let mut c = core();
    hold(&mut c, ReconcileReports { fills: vec![missed_fill("t1")], ..pass(Vec::new()) });
    assert_eq!(held_kinds(&c), vec![ReconcileDivergenceKind::MissingFill]);

    c.reconcile_reports(pass(Vec::new()));
    assert_eq!(
        c.cold
            .reconcile_announce
            .held(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
        0,
        "the announcer no longer holds it"
    );
    assert_eq!(
        c.cold.reconcile_alerts.len(),
        1,
        "…but the operator's row, and its confirm id, survive"
    );

    // …and it does not re-append on every later empty pass either.
    for _ in 0..10 {
        c.reconcile_reports(pass(Vec::new()));
    }
    assert_eq!(c.cold.reconcile_alerts.len(), 1, "an empty pass raises nothing at all");
}
