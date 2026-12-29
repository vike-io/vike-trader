//! What `resolve` HOLDS and never folds: an orphan local position, the orphan local orders' one
//! aggregated alert, and a drift whose legs would be priced at an unusable average price.

use super::*;

// --- OrphanLocalPosition resolution (diff's local-side position sweep) ---

fn orphan_local_position(symbol: &str, side: PositionSide, qty: f64) -> ReconcileDivergence {
    ReconcileDivergence::OrphanLocalPosition {
        venue: "binance".into(),
        symbol: symbol.into(),
        position_side: side,
        local_quantity: qty,
    }
}

#[test]
fn orphan_local_position_never_folds_an_event_under_any_policy() {
    // The load-bearing safety property: there is no defensible price for a synthetic close
    // (ReconcileLocalView carries qty only), so this kind resolves to ZERO events under EVERY policy —
    // including `synthesize`, which folds everything else it can.
    for policy in [
        ReconcilePolicy::default(), // Synthesize
        ReconcilePolicy::hybrid(),
        ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() },
        ReconcilePolicy { default: ReconcileMode::Hybrid, ..Default::default() },
    ] {
        let r = resolve(
            vec![orphan_local_position("BTCUSDT", PositionSide::Both, 1.0)],
            &table(),
            &policy,
            None,
            None,
        );
        assert!(r.events.is_empty(), "never auto-flattens a position ({policy:?}): {:?}", r.events);
        assert!(
            r.alerts.iter().all(|a| a.proposed_events.is_empty()),
            "investigate-only: a confirm must not flatten at a guessed price either ({policy:?})"
        );
    }
}

#[test]
fn orphan_local_position_is_a_silent_no_op_under_synthesize() {
    // NAMED RESIDUAL (module doc): `synthesize` folds this kind's empty event list, so nothing
    // folds AND nothing alerts — the same shape `AdoptionCase::SurfaceOnly` takes under an
    // auto-apply mode. An operator who wants the blind spot surfaced runs hybrid/quarantine.
    let r = resolve(
        vec![orphan_local_position("BTCUSDT", PositionSide::Both, 1.0)],
        &table(),
        &ReconcilePolicy::default(),
        None,
        None,
    );
    assert_eq!(r, ReconcilePassOutcome::default(), "synthesize: a true no-op");
}

#[test]
fn orphan_local_position_holds_one_dedup_keyed_alert_under_hybrid_and_quarantine() {
    // hybrid classifies it no-local-origin (an absent venue row is evidence-by-absence, which
    // an incomplete/symbol-scoped fetch produces just as readily as a genuinely closed
    // position), so BOTH held policies surface exactly one operator alert — and it is
    // dedup-keyed, because nothing heals this divergence and an un-keyed alert would append a
    // new row every pass.
    for policy in [
        ReconcilePolicy::hybrid(),
        ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() },
    ] {
        let r = resolve(
            vec![orphan_local_position("BTCUSDT", PositionSide::Both, -2.5)],
            &table(),
            &policy,
            None,
            None,
        );
        assert!(r.events.is_empty(), "{policy:?}");
        assert_eq!(r.alerts.len(), 1, "{policy:?}");
        let a = &r.alerts[0];
        assert_eq!(a.kind, ReconcileDivergenceKind::OrphanLocalPosition);
        assert_eq!(
            a.dedup_key.as_deref(),
            Some("position:BTCUSDT:BOTH"),
            "one row per (venue, symbol, side)"
        );
        assert!(a.proposed_events.is_empty(), "nothing an operator confirm could fold");
        assert!(a.recover_orders.is_empty());
        assert!(a.detail.contains("BTCUSDT"), "operator-readable: {}", a.detail);
        assert!(a.detail.contains("-2.5"), "carries the local qty: {}", a.detail);
        assert!(a.detail.contains("binance"), "names the venue: {}", a.detail);
    }
}

#[test]
fn orphan_local_position_bare_hybrid_default_matches_the_preset() {
    // The two classification sites must agree: `ReconcilePolicy::hybrid()`'s per-kind preset and
    // the bare `ReconcileMode::Hybrid` fallback (`is_local_origin`). Both must HOLD this kind.
    let bare = ReconcilePolicy { default: ReconcileMode::Hybrid, ..Default::default() };
    let preset = ReconcilePolicy::hybrid();
    let d = || vec![orphan_local_position("BTCUSDT", PositionSide::Both, 1.0)];
    assert_eq!(
        resolve(d(), &table(), &bare, None, None),
        resolve(d(), &table(), &preset, None, None)
    );
    assert_eq!(resolve(d(), &table(), &bare, None, None).alerts.len(), 1);
}

#[test]
fn orphan_local_position_dedup_key_separates_symbol_and_side() {
    // Hedge mode / multi-symbol: each (symbol, side) gets its own held row, so refreshing one
    // never overwrites another.
    let policy = ReconcilePolicy::hybrid();
    let d = vec![
        orphan_local_position("BTCUSDT", PositionSide::Long, 1.0),
        orphan_local_position("BTCUSDT", PositionSide::Short, -2.0),
        orphan_local_position("ETHUSDT", PositionSide::Both, 3.0),
    ];
    let r = resolve(d, &table(), &policy, None, None);
    let keys: Vec<_> = r.alerts.iter().filter_map(|a| a.dedup_key.clone()).collect();
    assert_eq!(
        keys,
        vec!["position:BTCUSDT:LONG", "position:BTCUSDT:SHORT", "position:ETHUSDT:BOTH"]
    );
}

#[test]
fn orphan_local_position_does_not_disturb_a_co_occurring_missing_fill() {
    // Non-interference: the sweep contributes nothing to the fill window and nothing to the
    // event stream, so a MissingFill in the same pass resolves byte-identically to a pass
    // without it.
    let policy = ReconcilePolicy::hybrid();
    let without = resolve(
        vec![ReconcileDivergence::MissingFill(ext_fill("t1"))],
        &table(),
        &policy,
        None,
        None,
    );
    let with = resolve(
        vec![
            ReconcileDivergence::MissingFill(ext_fill("t1")),
            orphan_local_position("ETHUSDT", PositionSide::Both, 4.0),
        ],
        &table(),
        &policy,
        None,
        None,
    );
    assert_eq!(with.events, without.events, "the fill's own events are untouched");
    assert_eq!(with.alerts.len(), without.alerts.len() + 1, "exactly one added alert");
}

// --- OrphanLocalOrder resolution (diff's local-side ORDER sweep; see the module doc) ---

fn orphan_order(order_client_id: &str) -> ReconcileDivergence {
    ReconcileDivergence::OrphanLocalOrder {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
    }
}

fn quarantine_policy() -> ReconcilePolicy {
    ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() }
}

#[test]
fn orphan_local_order_never_folds_an_event_under_any_policy() {
    // The load-bearing safety property, unchanged by making the kind visible: a synthesized
    // cancel would terminalize an order that may still be RESTING at the venue (this module
    // folds locally and calls no venue), so the kind resolves to ZERO events under EVERY
    // policy — and its alert proposes zero events, so an operator confirm cannot fold one
    // either.
    for policy in [
        ReconcilePolicy::default(), // Synthesize
        ReconcilePolicy::hybrid(),
        quarantine_policy(),
        ReconcilePolicy { default: ReconcileMode::Hybrid, ..Default::default() },
    ] {
        let r = resolve(vec![orphan_order("c-1")], &table(), &policy, None, None);
        assert!(r.events.is_empty(), "never folds ({policy:?}): {:?}", r.events);
        assert!(
            !r.events.iter().any(|e| matches!(e, Event::OrderCanceled(_))),
            "no policy may synthesize a cancel ({policy:?})"
        );
        assert!(
            r.alerts.iter().all(|a| a.proposed_events.is_empty() && a.recover_orders.is_empty()),
            "confirm is a pure acknowledgement — nothing to fold, nothing to re-register \
                 ({policy:?})"
        );
    }
}

#[test]
fn orphan_local_order_is_a_silent_no_op_under_synthesize() {
    // NAMED RESIDUAL (module doc), the same one `OrphanLocalPosition` carries: `synthesize`
    // folds this kind's empty event list, so nothing folds AND nothing alerts. An operator who
    // wants the blind spot surfaced runs hybrid/quarantine.
    let r = resolve(vec![orphan_order("c-1")], &table(), &ReconcilePolicy::default(), None, None);
    assert_eq!(r, ReconcilePassOutcome::default(), "synthesize: a true no-op");
}

#[test]
fn orphan_local_order_holds_one_dedup_keyed_alert_under_hybrid_and_quarantine() {
    // Both held policies surface ONE dedup-keyed, operator-readable, event-free row.
    for policy in [ReconcilePolicy::hybrid(), quarantine_policy()] {
        let r = resolve(vec![orphan_order("c-1")], &table(), &policy, None, None);
        assert!(r.events.is_empty(), "{policy:?}");
        assert_eq!(r.alerts.len(), 1, "{policy:?}: {:?}", r.alerts);
        let a = &r.alerts[0];
        assert_eq!(a.kind, ReconcileDivergenceKind::OrphanLocalOrder);
        assert_eq!(
            a.dedup_key.as_deref(),
            Some(ORPHAN_LOCAL_ORDER_KEY),
            "one held row per (venue, kind) — NOT one per order client id, see the module doc"
        );
        assert!(a.proposed_events.is_empty(), "nothing an operator confirm could fold");
        assert!(a.recover_orders.is_empty());
        assert!(a.detail.contains("c-1"), "names the order: {}", a.detail);
        assert!(a.detail.contains('1'), "carries the count: {}", a.detail);
    }
}

#[test]
fn orphan_local_order_bare_hybrid_default_matches_the_preset() {
    // The two classification sites must agree: `ReconcilePolicy::hybrid()`'s per-kind preset and
    // the bare `ReconcileMode::Hybrid` fallback (`is_local_origin`). Both must HOLD this kind —
    // the twin of `orphan_local_position_bare_hybrid_default_matches_the_preset`.
    let bare = ReconcilePolicy { default: ReconcileMode::Hybrid, ..Default::default() };
    let preset = ReconcilePolicy::hybrid();
    let d = || vec![orphan_order("c-1")];
    assert_eq!(
        resolve(d(), &table(), &bare, None, None),
        resolve(d(), &table(), &preset, None, None)
    );
    assert_eq!(resolve(d(), &table(), &bare, None, None).alerts.len(), 1);
}

#[test]
fn many_orphan_local_orders_aggregate_into_exactly_one_alert() {
    // The whole reason the order client id is NOT the dedup key: the held-alert store never self-clears
    // and its rows are cloned into every published snapshot, so a pass in which the venue
    // report echoes no client ids at all (every live order orphans at once) must still cost
    // ONE row. The count is exact; only the NAMED sample truncates.
    let d: Vec<ReconcileDivergence> =
        (0..ORPHAN_SAMPLE + 5).map(|i| orphan_order(&format!("c-{i:02}"))).collect();
    let n = d.len();
    let r = resolve(d, &table(), &ReconcilePolicy::hybrid(), None, None);
    assert_eq!(r.alerts.len(), 1, "{:?}", r.alerts);
    let detail = &r.alerts[0].detail;
    assert!(detail.starts_with(&format!("{n} live LOCAL order(s)")), "exact count: {detail}");
    assert!(detail.contains("(+5 more)"), "sample truncated with a remainder: {detail}");
    assert!(
        detail.contains("c-00"),
        "sorted sample starts at the lowest order client id: {detail}"
    );
    assert!(!detail.contains("c-12"), "beyond the sample cap: {detail}");
}

#[test]
fn a_steady_orphan_set_renders_a_byte_identical_detail() {
    // Sorting is load-bearing, not tidiness: the runtime REFRESHES a dedup-keyed row only when
    // the detail changed, so an unchanged orphan set arriving in a different registry order
    // must render the identical string (otherwise every pass writes a ring note and churns the
    // held row). A CHANGED set must move it.
    let p = ReconcilePolicy::hybrid();
    let fwd = resolve(vec![orphan_order("c-a"), orphan_order("c-b")], &table(), &p, None, None);
    let rev = resolve(vec![orphan_order("c-b"), orphan_order("c-a")], &table(), &p, None, None);
    assert_eq!(fwd.alerts[0].detail, rev.alerts[0].detail, "order-independent");
    let grown = resolve(
        vec![orphan_order("c-a"), orphan_order("c-b"), orphan_order("c-c")],
        &table(),
        &p,
        None,
        None,
    );
    assert_ne!(fwd.alerts[0].detail, grown.alerts[0].detail, "a changed set moves the detail");
}

#[test]
fn orphan_local_order_does_not_disturb_a_co_occurring_missing_fill() {
    // Non-interference: the sweep contributes nothing to the fill window and nothing to the
    // event stream, so a MissingFill in the same pass resolves byte-identically to a pass
    // without it. Its own alert is appended LAST (the aggregate summarizes the pass).
    let policy = ReconcilePolicy::hybrid();
    let without = resolve(
        vec![ReconcileDivergence::MissingFill(ext_fill("t1"))],
        &table(),
        &policy,
        None,
        None,
    );
    let with = resolve(
        vec![orphan_order("c-1"), ReconcileDivergence::MissingFill(ext_fill("t1"))],
        &table(),
        &policy,
        None,
        None,
    );
    assert_eq!(with.events, without.events, "the fill's own events are untouched");
    assert_eq!(with.alerts.len(), without.alerts.len() + 1, "exactly one added alert");
    assert_eq!(
        with.alerts.last().map(|a| a.kind),
        Some(ReconcileDivergenceKind::OrphanLocalOrder),
        "aggregate lands last"
    );
}

// --- a PositionDrift on a FLAT, UNPRICED venue row, held under EVERY policy (`flat_unpriced_drift`) ---

fn drift_at(local_quantity: f64, venue_qty: f64, avg_px: f64) -> ReconcileDivergence {
    let ReconcileDivergence::PositionDrift { mut report, local_quantity } =
        pos_drift(local_quantity, venue_qty)
    else {
        unreachable!()
    };
    report.average_price = avg_px;
    ReconcileDivergence::PositionDrift { report, local_quantity }
}

fn quarantine() -> ReconcilePolicy {
    ReconcilePolicy { default: ReconcileMode::Quarantine, ..Default::default() }
}

#[test]
fn a_held_flat_unpriced_drift_proposes_no_fill_and_names_the_local_drop() {
    for px in [0.0, f64::NAN, -1.0] {
        let r = resolve(vec![drift_at(8.34, 0.0, px)], &table(), &quarantine(), None, None);
        assert!(r.events.is_empty());
        let [a] = r.alerts.as_slice() else { panic!("one alert: {:?}", r.alerts) };
        assert_eq!(a.kind, ReconcileDivergenceKind::PositionDrift);
        assert!(a.proposed_events.is_empty(), "no fill at a price the venue did not report");
        assert_eq!(
            a.orphan_position,
            Some(ReconcileOrphanPosition {
                symbol: "BTCUSDT".into(),
                position_side: PositionSide::Both,
                local_quantity: 8.34,
                venue_qty: 0.0,
            })
        );
        assert!(a.detail.contains("local position's own average price"), "{}", a.detail);
        // The detail note must not move the dedup identity.
        assert_eq!(a.identity_detail, Some("binance BTCUSDT Both".to_string()));
    }
}

#[test]
fn a_held_drift_on_a_priced_row_is_unchanged() {
    // A flat row WITH a real price, and an ordinary resize: both keep their legs.
    for d in [drift_at(8.34, 0.0, 90.0), drift_at(1.0, 3.0, 100.0)] {
        let r = resolve(vec![d], &table(), &quarantine(), None, None);
        let [a] = r.alerts.as_slice() else { panic!("one alert") };
        assert_eq!(a.proposed_events.len(), 1, "the venue-priced leg is still proposed");
        assert_eq!(a.orphan_position, None);
        assert!(!a.confirm_refused);
        assert!(!a.detail.contains("local position's own average price"), "{}", a.detail);
    }
}

/// A row that is not flat but carries no usable price: every leg `synth_position_legs` makes is
/// priced at it. Local long 5 reduced to 3 sells 2 at `0` (a fake loss of 200 at a 100 basis), a sign
/// flip closes AND opens at `0`, a local-flat drift opens at `0`.
fn unpriced_non_flat_cases() -> Vec<ReconcileDivergence> {
    vec![
        drift_at(5.0, 3.0, 0.0),
        drift_at(5.0, -3.0, 0.0),
        drift_at(0.0, 3.0, 0.0),
        drift_at(5.0, 3.0, f64::NAN),
        drift_at(5.0, 3.0, -1.0),
        drift_at(5.0, 3.0, f64::INFINITY),
    ]
}

#[test]
fn a_non_flat_unpriced_drift_is_held_and_its_confirm_refuses_under_every_policy() {
    for policy in every_policy() {
        for d in unpriced_non_flat_cases() {
            let r = resolve(vec![d.clone()], &table(), &policy, None, None);
            assert!(r.events.is_empty(), "nothing folds at an unusable price: {:?}", r.events);
            let [a] = r.alerts.as_slice() else { panic!("one held alert: {:?}", r.alerts) };
            assert_eq!(a.kind, ReconcileDivergenceKind::PositionDrift);
            assert!(a.proposed_events.is_empty(), "no leg priced at the venue's figure: {d:?}");
            assert_eq!(a.orphan_position, None, "a local drop would not reach the venue's size");
            assert!(a.confirm_refused, "{d:?} under {policy:?}");
            assert!(a.detail.contains("REFUSES"), "{}", a.detail);
            // The detail note must not move the dedup identity.
            assert_eq!(a.identity_detail, Some("binance BTCUSDT Both".to_string()));
        }
    }
}

/// **A spot wallet holding LESS than the strategy bought** (coins sold or withdrawn by hand; the spot rule,
/// owner 2026-11-11): held under EVERY policy, never folded by itself, and its confirm SHRINKS the local
/// position to the wallet's figure at the strategy's own average price (zero PnL), instead of refusing.
#[test]
fn a_spot_wallet_below_the_book_is_held_and_its_confirm_shrinks_to_the_wallet() {
    let spot = |d: ReconcileDivergence| {
        let ReconcileDivergence::PositionDrift { mut report, local_quantity } = d else {
            unreachable!()
        };
        report.margin_mode = vike_model::MarginMode::Cash;
        ReconcileDivergence::PositionDrift { report, local_quantity }
    };
    for policy in every_policy() {
        let r = resolve(vec![spot(drift_at(5.0, 3.0, 0.0))], &table(), &policy, None, None);
        assert!(r.events.is_empty(), "never folded by itself: {:?}", r.events);
        let [a] = r.alerts.as_slice() else { panic!("one held alert: {:?}", r.alerts) };
        assert_eq!(a.kind, ReconcileDivergenceKind::PositionDrift);
        assert!(a.proposed_events.is_empty(), "no fill at the wallet's 0.0");
        assert!(!a.confirm_refused, "under {policy:?}");
        assert_eq!(
            a.orphan_position.as_ref().map(|o| o.local_quantity),
            Some(5.0),
            "under {policy:?}"
        );
        assert_eq!(a.orphan_position.as_ref().map(|o| o.venue_qty), Some(3.0), "to the wallet's 3");
        assert!(a.detail.contains("spot wallet"), "{}", a.detail);
        assert_eq!(a.identity_detail, Some("binance BTCUSDT Both".to_string()));
    }
}

#[test]
fn a_dust_venue_row_counts_as_flat_and_a_wider_one_does_not() {
    for policy in every_policy() {
        let r = resolve(vec![drift_at(5.0, 1e-12, 0.0)], &table(), &policy, None, None);
        assert!(r.events.is_empty());
        let [a] = r.alerts.as_slice() else { panic!("one held alert: {:?}", r.alerts) };
        assert_eq!(a.orphan_position.as_ref().map(|o| o.local_quantity), Some(5.0), "dust is flat");
        assert!(!a.confirm_refused);
        assert!(a.detail.contains("local position's own average price"), "{}", a.detail);

        let r = resolve(vec![drift_at(5.0, 1e-6, 0.0)], &table(), &policy, None, None);
        let [a] = r.alerts.as_slice() else { panic!("one held alert: {:?}", r.alerts) };
        assert!(a.confirm_refused && a.orphan_position.is_none(), "1e-6 is a real quantity");
    }
}

fn external_at(venue_qty: f64, avg_px: f64) -> ReconcileDivergence {
    let ReconcileDivergence::PositionDrift { report, .. } = drift_at(0.0, venue_qty, avg_px) else {
        unreachable!()
    };
    ReconcileDivergence::PositionOnlyExternal(report)
}

#[test]
fn an_unpriced_external_position_is_held_and_never_adopted_at_cost_basis_zero() {
    for policy in every_policy() {
        let r = resolve(vec![external_at(3.0, 0.0)], &table(), &policy, None, None);
        assert!(r.events.is_empty(), "nothing is adopted at cost basis 0: {:?}", r.events);
        let [a] = r.alerts.as_slice() else { panic!("one held alert: {:?}", r.alerts) };
        assert_eq!(a.kind, ReconcileDivergenceKind::PositionOnlyExternal);
        assert!(a.proposed_events.is_empty() && a.orphan_position.is_none());
        assert!(a.confirm_refused, "under {policy:?}");
    }
    // A PRICED external position resolves exactly as before: adopted under synthesize, a held
    // alert with its leg under quarantine.
    let r =
        resolve(vec![external_at(3.0, 100.0)], &table(), &ReconcilePolicy::default(), None, None);
    assert_eq!(r.events.len(), 1);
    assert!(r.alerts.is_empty());
    let r = resolve(vec![external_at(3.0, 100.0)], &table(), &quarantine(), None, None);
    let [a] = r.alerts.as_slice() else { panic!("one alert") };
    assert_eq!(a.proposed_events.len(), 1);
    assert!(!a.confirm_refused);
}

#[test]
fn a_non_flat_unpriced_drift_netted_against_a_missing_fill_acknowledges_and_does_not_refuse() {
    for policy in every_policy() {
        // local 5, venue 2 at 0, a missed sell of 1: the residual leg (5 -> 3) is priced at 0.
        let d = vec![missing_fill(-1, 1.0, "t-mf"), drift_at(5.0, 2.0, 0.0)];
        let r = resolve(d, &table(), &policy, None, None);
        let drift = r
            .alerts
            .iter()
            .find(|a| a.kind == ReconcileDivergenceKind::PositionDrift)
            .expect("drift");
        assert!(drift.proposed_events.is_empty() && drift.orphan_position.is_none());
        assert!(!drift.confirm_refused, "the next pass re-checks what is left");
        assert!(drift.detail.contains("nets into it"), "{}", drift.detail);
        for e in &r.events {
            if let Event::Fill(f) = e {
                assert_eq!(f.last_price, 100.0, "nothing is priced at the row's 0.0: {policy:?}");
            }
        }
    }
}

#[test]
fn an_unpriced_row_whose_resolution_prices_no_leg_is_not_held() {
    // The missed sell of 1 explains the whole 3 -> 2 move: no residual leg, so no price is used.
    let d = vec![missing_fill(-1, 1.0, "t-mf"), drift_at(3.0, 2.0, 0.0)];
    let r = resolve(d, &table(), &ReconcilePolicy::hybrid(), None, None);
    assert!(r.alerts.is_empty(), "{:?}", r.alerts);
    assert_eq!(r.events.len(), 2, "the external accept and the fill, as ever");
}

/// The policies that fold a `PositionDrift` blind (`synthesize`, the default; `hybrid`) and the ones
/// that hold it, as one list: a flat-unpriced drift must come out the same under all of them.
fn every_policy() -> [ReconcilePolicy; 4] {
    [
        ReconcilePolicy::default(),
        ReconcilePolicy::hybrid(),
        quarantine(),
        ReconcilePolicy::external_quarantine(),
    ]
}

#[test]
fn a_flat_unpriced_drift_is_held_with_the_local_drop_under_every_policy() {
    for policy in every_policy() {
        let r = resolve(vec![drift_at(2.0, 0.0, 0.0)], &table(), &policy, None, None);
        assert!(r.events.is_empty(), "nothing folds at the venue's 0.0: {:?}", r.events);
        let [a] = r.alerts.as_slice() else { panic!("one held alert: {:?}", r.alerts) };
        assert!(a.proposed_events.is_empty());
        assert_eq!(a.orphan_position.as_ref().map(|o| o.local_quantity), Some(2.0));
        assert!(a.detail.contains("local position's own average price"), "{}", a.detail);
    }
}

#[test]
fn a_flat_unpriced_drift_netted_against_a_missing_fill_is_held_with_no_event_under_every_policy() {
    for policy in every_policy() {
        let d = vec![missing_fill(-1, 1.0, "t-mf"), drift_at(3.0, 0.0, 0.0)];
        let r = resolve(d, &table(), &policy, None, None);
        let drift = r
            .alerts
            .iter()
            .find(|a| a.kind == ReconcileDivergenceKind::PositionDrift)
            .expect("drift");
        assert!(drift.proposed_events.is_empty(), "no leg at the venue's 0.0 to fold at a confirm");
        assert_eq!(drift.orphan_position, None, "a drop would end at the wrong size");
        assert!(drift.detail.contains("nets into it"), "{}", drift.detail);
        // Nothing the pass folds is priced at the row's 0.0: only the missed fill's own events.
        for e in &r.events {
            if let Event::Fill(f) = e {
                assert_eq!(f.last_price, 100.0, "under {policy:?}");
            }
        }
    }
    // The missed fill itself still folds under hybrid, exactly as before.
    let d = vec![missing_fill(-1, 1.0, "t-mf"), drift_at(3.0, 0.0, 0.0)];
    let r = resolve(d, &table(), &ReconcilePolicy::hybrid(), None, None);
    assert_eq!(r.events.len(), 2, "the external accept and the fill");
}

#[test]
fn a_priced_drift_still_folds_under_the_folding_policies() {
    for policy in [ReconcilePolicy::default(), ReconcilePolicy::hybrid()] {
        // flat but PRICED, an ordinary resize: each still folds its leg
        for d in [drift_at(8.34, 0.0, 90.0), drift_at(1.0, 3.0, 100.0)] {
            let r = resolve(vec![d], &table(), &policy, None, None);
            assert!(r.alerts.is_empty(), "{:?}", r.alerts);
            assert_eq!(r.events.len(), 1, "unchanged under {policy:?}");
        }
        // a sign flip with a price still closes AND opens
        let r = resolve(vec![drift_at(5.0, -3.0, 100.0)], &table(), &policy, None, None);
        assert!(r.alerts.is_empty());
        assert_eq!(r.events.len(), 2, "unchanged under {policy:?}");
    }
}
