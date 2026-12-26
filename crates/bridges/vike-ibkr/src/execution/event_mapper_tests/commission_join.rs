//! The two-message join: a commission before its execution, and a stranded execution recovered from the venue.

use super::*;

// -----------------------------------------------------------------------------------------
// Commission-before-exec: the arrival order IBKR explicitly permits (`ibapi` 3.2.1's
// `CommissionReport`, https://docs.rs/ibapi/3.2.1/ibapi/orders/struct.CommissionReport.html).
// Before the reverse index existed, the commission was discarded on arrival AND its execution then
// stranded in `pending` forever, so the fill was never emitted at all.
// -----------------------------------------------------------------------------------------

#[test]
fn commission_before_execution_emits_exactly_one_fill_instead_of_dropping_it() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let parked = lifecycle(m.on_commission_report(IbkrCommissionReport {
        exec_id: "e1".into(),
        commission: 1.25,
        currency: "USD".into(),
    }));
    assert!(parked.is_empty(), "the commission alone emits nothing — it is parked, not dropped");
    let evs = lifecycle(m.on_execution_details(IbkrExecutionDetails {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        exec_id: "e1".into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares: 10.0,
        price: 190.0,
        ts: 5,
        ..Default::default()
    }));
    match evs.as_slice() {
        [Event::OrderFilled(f)] => {
            assert_eq!(f.order_client_id, key("order-client-id-A"));
            assert_eq!(f.fill.trade_id, "e1");
            assert_eq!(f.fill.last_qty, 10.0);
            assert_eq!(f.fill.last_price, 190.0);
            // the parked half's values are carried onto the fill, not defaulted away
            assert_eq!(f.fill.commission, 1.25);
            assert_eq!(f.fill.commission_asset, vike_model::Asset::from_word("USD"));
            assert_eq!(f.fill.timestamp, 5);
        }
        other => panic!("expected exactly one OrderFilled, got {other:?}"),
    }
    assert!(m.commissions.is_empty(), "the park is consumed by the join");
    assert!(m.pending.is_empty(), "nothing strands in pending");
}

#[test]
fn both_arrival_orders_produce_an_identical_fill() {
    // The join is by exec_id, never by arrival, so the two orderings must be indistinguishable
    // downstream — the property `ibapi` 3.2.1's docs prescribe.
    let fill_of = |commission_first: bool| -> FillEvent {
        let mut m = mapper_submitted("order-client-id-A", 101, 3.0);
        let c =
            IbkrCommissionReport { exec_id: "e1".into(), commission: 0.75, currency: "USD".into() };
        let d = IbkrExecutionDetails {
            order_id: 101,
            order_ref: "order-client-id-A".into(),
            exec_id: "e1".into(),
            symbol: "AAPL.SMART.USD".into(),
            side_buy: false,
            shares: 3.0,
            price: 188.5,
            ts: 42,
            ..Default::default()
        };
        let evs = lifecycle(if commission_first {
            assert!(m.on_commission_report(c).is_empty());
            m.on_execution_details(d)
        } else {
            assert!(m.on_execution_details(d).is_empty());
            m.on_commission_report(c)
        });
        match evs.as_slice() {
            [Event::OrderFilled(f)] => f.fill.clone(),
            other => panic!("expected exactly one OrderFilled, got {other:?}"),
        }
    };
    assert_eq!(fill_of(true), fill_of(false));
}

#[test]
fn commission_before_execution_still_synthesizes_the_accept_first() {
    // Exec-before-open AND commission-before-exec at once: the accept must still lead, so the
    // FSM sees a valid [Accepted, Filled] pair from the single call.
    let mut m = mapper_with("order-client-id-A", 101);
    assert!(commission(&mut m, "e1").is_empty());
    let evs = exec(&mut m, 101, "order-client-id-A", "e1", 10.0);
    match evs.as_slice() {
        [Event::OrderAccepted(a), Event::OrderFilled(f)] => {
            assert_eq!(a.order_client_id, key("order-client-id-A"));
            assert_eq!(f.order_client_id, key("order-client-id-A"));
        }
        other => panic!("expected [OrderAccepted, OrderFilled], got {other:?}"),
    }
}

#[test]
fn commission_first_partials_account_identically_to_execution_first() {
    // Both legs reversed: `fill_state`'s partial-vs-final accounting must be unchanged, since
    // it advances in the shared `join_fill` rather than in either arrival path.
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(commission(&mut m, "e1").is_empty());
    assert_matches!(
        exec(&mut m, 101, "order-client-id-A", "e1", 4.0).as_slice(),
        [Event::OrderPartiallyFilled(_)]
    );
    assert!(commission(&mut m, "e2").is_empty());
    assert_matches!(
        exec(&mut m, 101, "order-client-id-A", "e2", 6.0).as_slice(),
        [Event::OrderFilled(_)]
    );
    // forgotten on the final fill, exactly as in the exec-first ordering
    assert!(exec(&mut m, 101, "", "e3", 1.0).is_empty());
}

#[test]
fn duplicate_commission_does_not_double_emit_a_fill() {
    let mut m = mapper_submitted("order-client-id-A", 101, 5.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 5.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderFilled(_)]);
    // IB re-sends the same commissionReport. The fill for e1 already emitted, so the duplicate
    // is DROPPED at the top of `on_commission_report` — emitting nothing and, unlike before the
    // `emitted` index existed, not PARKING either (a park here would leak one `commissions`
    // entry per re-delivered commission, which a `reqExecutions` replay produces by the dozen).
    assert!(commission(&mut m, "e1").is_empty());
    assert!(commission(&mut m, "e1").is_empty());
    assert!(m.commissions.is_empty(), "a commission for an emitted fill must not park");
}

#[test]
fn parked_commission_is_released_once_its_execution_proves_unroutable() {
    // The DEFINITIVE expiry: the execution arrives but resolves to no local order, so the pair
    // can never join and the park must not be held for the process lifetime.
    let mut m = mapper_submitted("order-client-id-A", 101, 5.0);
    assert!(commission(&mut m, "ext-1").is_empty());
    assert_eq!(m.commissions.len(), 1);
    let evs = exec(&mut m, 999, "", "ext-1", 3.0); // order 999 was never bound
    assert!(evs.is_empty(), "an unroutable execution still emits nothing");
    assert!(m.commissions.is_empty(), "the park is released, not held forever");
    assert!(m.pending.is_empty());
}

#[test]
fn parked_commissions_are_capped_and_evict_the_oldest_first() {
    // The BACKSTOP expiry: the key is a venue-supplied exec_id, so the map is bounded.
    let mut m = mapper_submitted("order-client-id-A", 101, 1.0);
    for i in 0..MAX_PARKED_COMMISSIONS {
        assert!(commission(&mut m, &format!("orphan-{i}")).is_empty());
    }
    assert_eq!(m.commissions.len(), MAX_PARKED_COMMISSIONS);
    // One more park evicts the OLDEST, never the newest (which is the one still mid-race).
    assert!(commission(&mut m, "newest").is_empty());
    assert_eq!(m.commissions.len(), MAX_PARKED_COMMISSIONS, "the cap holds");
    assert!(!m.commissions.contains_key("orphan-0"), "the oldest park is the one evicted");
    assert!(m.commissions.contains_key("orphan-1"));
    assert!(m.commissions.contains_key("newest"), "the newest park survives");
    // The surviving park still joins normally — the cap does not break the live pair.
    assert_matches!(
        exec(&mut m, 101, "order-client-id-A", "newest", 1.0).as_slice(),
        [Event::OrderFilled(_)]
    );
}

// -----------------------------------------------------------------------------------------
// The MIRROR leak (#949's documented residual): an execution whose commissionReport never
// arrives, on an order that is never cancelled, was held forever and its fill NEVER emitted —
// position and realized PnL silently short. Cured by RECOVERING the real commission from the
// venue (`sweep_pending` → the exec loop's `reqExecutions`), never by inventing one.
// -----------------------------------------------------------------------------------------

#[test]
fn a_fresh_pending_entry_is_not_swept_before_the_grace_window() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 10.0);
    // The first sweep only STAMPS the entry (the mapper has no clock, so it cannot have been
    // stamped at arrival) — it can never fire on the same pass that discovers it.
    assert!(m.sweep_pending(1_000, 15_000).is_empty());
    assert!(m.sweep_pending(1_000 + 14_999, 15_000).is_empty(), "one ms short of the window");
    assert_eq!(m.pending.len(), 1, "the sweep removes nothing");
}

#[test]
fn an_ordinary_pair_that_joins_promptly_is_never_swept() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 10.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderFilled(_)]);
    // Nothing buffered ⇒ no re-request is ever provoked on the happy path, at any age.
    assert!(m.sweep_pending(i64::MAX / 2, 15_000).is_empty());
}

#[test]
fn a_stranded_execution_is_reported_for_recovery_then_escalated_once() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 10.0);
    let mut now = 0;
    m.sweep_pending(now, 15_000); // stamp
    // Each attempt restarts the entry's clock, so the ladder is one request per grace window.
    for attempt in 1..=MAX_PENDING_RECOVERY_ATTEMPTS {
        now += 15_000;
        let s = m.sweep_pending(now, 15_000);
        assert_eq!(s.recover, vec!["e1".to_string()], "attempt {attempt}");
        assert!(s.stranded.is_empty(), "attempt {attempt} must not escalate yet");
    }
    // Budget spent → ONE stranded row carrying everything an operator needs to see what the
    // platform is short.
    now += 15_000;
    let s = m.sweep_pending(now, 15_000);
    assert!(s.recover.is_empty(), "no fourth request");
    assert_eq!(
        s.stranded,
        vec![StrandedFill {
            exec_id: "e1".into(),
            order_client_id: "order-client-id-A".into(),
            order_id: 101,
            symbol: "AAPL.SMART.USD".into(),
            side: 1,
            shares: 10.0,
            price: 190.0,
        }]
    );
    // …and never again: the escalation is reported once, not once per second forever.
    now += 15_000;
    assert!(m.sweep_pending(now, 15_000).is_empty());
}

#[test]
fn a_stranded_execution_is_never_evicted_so_a_late_commission_still_emits_its_fill() {
    // The #949 constraint this design is built around: evicting a `pending` entry would lose
    // THE FILL, so the sweep annotates and never removes. Even past escalation the entry is
    // still joinable — and it joins with the REAL commission, never a fabricated 0.0.
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 10.0);
    let mut now = 0;
    for _ in 0..(MAX_PENDING_RECOVERY_ATTEMPTS + 3) {
        m.sweep_pending(now, 15_000);
        now += 15_000;
    }
    assert_eq!(m.pending.len(), 1, "escalation holds the entry, it does not drop it");
    match m
        .on_commission_report(IbkrCommissionReport {
            exec_id: "e1".into(),
            commission: 1.75,
            currency: "USD".into(),
        })
        .as_slice()
    {
        [Event::Fill(bare), Event::OrderFilled(f)] => {
            assert_eq!(bare.trade_id, f.fill.trade_id);
            assert_eq!(bare.commission, f.fill.commission);
            assert_eq!(f.fill.commission, 1.75, "the REAL commission, not a fabricated 0.0");
            assert_eq!(f.fill.last_qty, 10.0);
        }
        other => panic!("expected exactly one OrderFilled, got {other:?}"),
    }
    assert!(m.pending.is_empty());
}

#[test]
fn the_venue_replay_of_a_stranded_pair_emits_the_fill_with_the_real_commission() {
    // The whole recovery round trip, as the exec loop drives it: the commission is lost, the
    // sweep asks for it, IBKR re-delivers BOTH halves, and the ordinary join emits the fill.
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(
        exec(&mut m, 101, "order-client-id-A", "e1", 10.0).is_empty(),
        "no fill without a commission"
    );
    m.sweep_pending(0, 15_000);
    assert_eq!(m.sweep_pending(15_000, 15_000).recover, vec!["e1".to_string()]);
    // `reqExecutions` replays the execution AND its commission report (in either order — the
    // join is by exec_id, never by arrival).
    assert!(
        exec(&mut m, 101, "order-client-id-A", "e1", 10.0).is_empty(),
        "replayed exec re-buffers"
    );
    match m
        .on_commission_report(IbkrCommissionReport {
            exec_id: "e1".into(),
            commission: 2.5,
            currency: "USD".into(),
        })
        .as_slice()
    {
        [Event::Fill(bare), Event::OrderFilled(f)] => {
            assert_eq!(bare.trade_id, f.fill.trade_id);
            assert_eq!(bare.commission, f.fill.commission);
            assert_eq!(f.fill.trade_id, "e1");
            assert_eq!(f.fill.commission, 2.5);
        }
        other => panic!("expected exactly one OrderFilled, got {other:?}"),
    }
    assert!(m.pending.is_empty(), "nothing strands after the recovery");
}
