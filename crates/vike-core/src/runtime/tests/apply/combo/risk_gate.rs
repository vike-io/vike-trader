//! A combo through the risk gate: the capability refusal, the legs' accumulated margin and exposure.

use super::*;
use vike_order_sessions::OrderSessions;

#[test]
fn combo_on_unsupported_venue_gets_a_terminal_reject_never_a_silent_drop() {
    // The emitter-split contract: no order may vanish. A venue that cannot take a combo must
    // still produce a full terminal lifecycle locally, because no venue client will.
    let mut c = test_core();
    mark_combo_legs(&mut c, 100.0);
    let before_sequence = c.hot.order_client_id_gen.state().1;

    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, false, EngineRoute::Payload);

    // the reject NAMES the order (as `lower_submit`'s capability reject does), so its builder is
    // attributed the event; it is registered TERMINAL, never live
    assert_eq!(order_client_ids.len(), 1, "the capability reject names the order it rejected");
    assert!(
        c.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_ids[0].as_str()))
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    assert_eq!(
        c.hot.order_client_id_gen.state().1,
        before_sequence + 1,
        "ONE order client id is minted for the combo"
    );
    // the order exists and is TERMINAL — not dropped
    assert_eq!(c.hot.engine.registry.len(), 1);
    let mo = c.hot.engine.registry.values().next().unwrap();
    assert_eq!(mo.status, vike_model::OrderStatus::Rejected, "must reach a TERMINAL state");
    let rejected = twin_of(&mut c, vike_model::events::EventKind::OrderRejected);
    let unsupported =
        crate::runtime::refusals::RefusalCoreOrder::ComboUnsupported { venue: Venue::Sim };
    assert_eq!(rejected, Some(unsupported.error_code()), "no combo support");
}

#[test]
fn combo_passing_the_gate_mints_exactly_one_order_client_id_and_submits() {
    // ONE order client id for the WHOLE combo — not one per leg — carrying both legs on one request.
    let mut c = test_core();
    mark_combo_legs(&mut c, 100.0);
    let before_sequence = c.hot.order_client_id_gen.state().1;

    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);

    assert_eq!(
        order_client_ids.len(),
        1,
        "ONE order client id for the whole combo, never one per leg"
    );
    assert_eq!(c.hot.order_client_id_gen.state().1, before_sequence + 1, "exactly one mint");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "ONE order reaches the venue");
    let sent = &c.hot.engine.client.submissions[0];
    assert_eq!(
        sent.order_client_id,
        vike_order_sessions::test_support::key(order_client_ids[0].as_str())
    );
    assert_eq!(sent.combo_legs.len(), 2, "both legs ride the one request");
    // the SIGNED net limit rides through verbatim — never absolute-valued, never clamped
    assert_eq!(sent.price, Some(-0.0125));
    assert!(
        c.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_ids[0].as_str())),
        "registered as ONE OrderRecord"
    );
}

#[test]
fn combo_denied_by_the_gate_emits_order_denied_and_submits_nothing() {
    // A combo veto must surface exactly as a single-order veto does: an `OrderDenied` event,
    // nothing on the wire, and no registry entry.
    let mut c = test_core();
    mark_combo_legs(&mut c, 100.0);
    c.hot.engine.trading_state = TradingState::Halted; // the gate's kill switch precedes all else
    let denied_before = c.hot.engine.events_dropped_order_unknown;

    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);

    assert_denied_combo(&c, &order_client_ids, "a denied combo");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    assert!(c.hot.engine.registry.is_empty(), "a denied combo never enters the registry");
    let denial = twin_of(&mut c, vike_model::events::EventKind::OrderDenied);
    assert_eq!(denial, Some(vike_model::RefusalOrderDenial::Halted.error_code()), "combo DENIED");
    // the OrderDenied really was published (an unregistered order client id is counted as it routes)
    assert!(c.hot.engine.events_dropped_order_unknown > denied_before, "OrderDenied was published");
    // the denied path stamps the engine clock BEFORE the gate, like the single-order path
    // (adversarial review, minor #3)
    assert_eq!(c.hot.engine.now_ms, 7, "a denied combo must not leave now_ms stale");
}

#[test]
fn combo_legs_accumulate_so_individually_affordable_legs_are_collectively_denied() {
    // THE point of the whole PR: #453 built leg-by-leg ACCUMULATION (each admitted leg's
    // initial margin is threaded onto the next leg's `margin_used`) precisely so N legs cannot
    // each fit inside the same unchanged free buying power. That behavior only means something
    // once a production caller supplies real per-symbol facts — this test proves it does.
    //
    // Sized so ONE leg fits the account and TWO do not: equity 1000, 100% initial margin, mark 100,
    // multiplier 1, qty 6 ⇒ each leg needs 6 × 100 × 1 × 1.0 = 600. Leg 1 is admitted
    // (600 <= 1000 free); leg 2 then sees margin_used 600, i.e. only 400 free against another
    // 600 ⇒ the COMBO is denied. (`Account::new`'s first argument is the contract MULTIPLIER,
    // not cash — the account's equity comes from `equity_seed` below.)
    let mut limits = RiskLimits::new();
    limits.initial_margin_requirement = Some(1.0);
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let market = Arc::new(MarketConflation {
        state: Mutex::new(MarketConflationState::default()),
        drops: AtomicU64::new(0),
    });
    let snapshot = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        engine.venue.word(),
        &engine.symbol,
        vike_order_sessions::test_support::table(),
    )));
    let mut c = assemble_core(
        engine,
        Vec::new(),
        CoreConfig::default(),
        market,
        snapshot,
        Arc::new(AtomicU64::new(0)),
    );
    c.hot.engine.equity_seed = 1000.0;
    mark_combo_legs(&mut c, 100.0);

    let order_client_ids = c.lower_combo(combo_spec(6.0), 7, true, EngineRoute::Payload);

    assert_denied_combo(
        &c,
        &order_client_ids,
        "legs that individually fit must COLLECTIVELY be denied",
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let (leg, reason) = denied_leg(&mut c);
    // the SECOND leg is the one that breaks the budget — proving leg 1 was admitted first and
    // its commitment was carried forward, which is the accumulation contract itself.
    assert_eq!(
        leg, "BTC-27MAR26-120000-C",
        "the SECOND leg must be the one denied (accumulation), got: {reason:?}"
    );

    // And the same combo at a size BOTH legs fit (qty 2 ⇒ 200 each, 400 total <= 1000) passes,
    // so the denial above is a budget verdict rather than a blanket combo refusal.
    let ok = c.lower_combo(combo_spec(2.0), 8, true, EngineRoute::Payload);
    assert_eq!(ok.len(), 1, "a combo that fits in aggregate is admitted");
}

/// **THE ACCOUNT-AGGREGATE CEILING ACCUMULATES ACROSS COMBO LEGS TOO** — the exposure twin of
/// the margin accumulation directly above, and the only test that drives
/// `RiskGate::check_combo`'s `committed_notional`.
///
/// `leg_context` reports every leg the account as it stood BEFORE the combo — it is a snapshot, and
/// it has to be, because the legs have not been sent. So without a running total each leg is
/// judged against the same unchanged ceiling and an N-leg combo consumes N times what one leg
/// was allowed: the buying-power hole #453 closed, wearing the exposure axis. This is the
/// production caller that makes the accumulation mean something.
///
/// Sized so ONE leg fits and TWO do not: ceiling 900, mark 100, qty 6 ⇒ each leg projects 600.
/// Leg 1 is admitted (600 ≤ 900); leg 2 then sees 600 already committed against its own 600 and
/// the COMBO is denied — under the account reason, not the per-symbol one, which is never armed
/// here at all.
#[test]
fn combo_legs_accumulate_against_the_account_ceiling_too() {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits { max_account_exposure: Some(900.0), ..RiskLimits::new() }),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let market = Arc::new(MarketConflation {
        state: Mutex::new(MarketConflationState::default()),
        drops: AtomicU64::new(0),
    });
    let snapshot = Arc::new(ArcSwap::from_pointee(CoreSnapshot::empty(
        engine.venue.word(),
        &engine.symbol,
        vike_order_sessions::test_support::table(),
    )));
    let mut c = assemble_core(
        engine,
        Vec::new(),
        CoreConfig::default(),
        market,
        snapshot,
        Arc::new(AtomicU64::new(0)),
    );
    mark_combo_legs(&mut c, 100.0);

    let order_client_ids = c.lower_combo(combo_spec(6.0), 7, true, EngineRoute::Payload);

    assert_denied_combo(
        &c,
        &order_client_ids,
        "two legs that each fit must COLLECTIVELY be denied",
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let (leg, reason) = denied_leg(&mut c);
    let ceiling = vike_risk::RefusalExecutionRisk::OverAccountExposure { projected: 0.0, cap: 0.0 };
    assert_eq!(
        reason.id,
        ceiling.error_code().id,
        "the ACCOUNT ceiling must be what refused it, under its own reason: {reason:?}"
    );
    assert_eq!(
        leg, "BTC-27MAR26-120000-C",
        "…and the SECOND leg must be the one denied, which is the accumulation itself: \
             {reason:?}"
    );

    // And the same combo at a size both legs fit in AGGREGATE (2 × 200 = 400 ≤ 900) is
    // admitted, so the denial above is a budget verdict rather than a blanket combo refusal —
    // and the ceiling is genuinely armed on this path in both directions.
    let ok = c.lower_combo(combo_spec(2.0), 8, true, EngineRoute::Payload);
    assert_eq!(ok.len(), 1, "a combo that fits in aggregate is admitted");
}

/// REGRESSION (adversarial review, MAJOR #1). The `margin_used` baseline must price a MARKED
/// open position with NO per-symbol initial margin override exactly as `gate_and_register` does — falling
/// back to the priced symbol's own `initial_margin_requirement` — never silently skipping it. The divergence arms
/// exactly when the global `initial_margin_requirement` is None and margin was armed per-symbol, which is
/// precisely what `Command::SetMargin` produces (it only writes `initial_margin_by_symbol`): the old skip
/// saw the whole equity as free and ADMITTED a combo whose naked legs would be DENIED —
/// violating the gate's own invariant ("a combo must never pass a gate its naked legs would
/// fail").
#[test]
fn combo_margin_baseline_counts_no_override_positions_like_the_single_path() {
    let mut c = test_core();
    c.hot.engine.equity_seed = 1000.0;
    // margin armed PER-SYMBOL only (Command::SetMargin's exact shape): global im stays None
    for leg in combo_spec(1.0).legs {
        c.hot
            .engine
            .gate
            .limits
            .symbol_rows
            .set_initial_margin(vike_marketdata::Symbol::new(&leg.symbol), 1.0);
    }
    mark_combo_legs(&mut c, 100.0);
    // a MARKED open position on a FOREIGN symbol with NO per-symbol initial margin override:
    // 9 × 100 × 1, priced at the order/leg symbol's fallback rate 1.0 ⇒ 900 of the 1000
    // equity is already spoken for (mark == average_price, so equity stays exactly 1000)
    c.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "FOREIGN"), PositionSide::Both),
        vike_execution::PositionEntry { size: 9.0, average_price: 100.0, ..Default::default() },
    );
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "FOREIGN",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    // the margin fold is resolver-priced now — feed the board the same price the live
    // write-sites would store alongside `account.set_mark`
    c.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "FOREIGN"),
        100.0,
        0,
    );

    // the NAKED leg is denied by the single-order path: free = 1000 − 900 = 100 while the
    // leg needs 2 × 100 × 1.0 = 200 (explicit limit price: the single-symbol engine's
    // `mark()` prices off the MOUNTED symbol, which this test never marks)
    let leg1 = combo_spec(1.0).legs[0].symbol;
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key("naked"),
            venue: vike_model::Venue::Sim,
            symbol: leg1.as_str().into(),
            side: 1,
            qty: 2.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(100.0),
            ..Default::default()
        })),
        0,
    );
    assert!(
        c.hot.engine.client.submissions.is_empty(),
        "precondition: the naked leg is DENIED by the single-order path"
    );

    // CONSISTENCY, asserted directly: the combo carrying that same leg must be denied too.
    // (The old skip priced FOREIGN at 0, saw 1000 free, and admitted BOTH legs.)
    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert_denied_combo(
        &c,
        &order_client_ids,
        "the combo must fail exactly where its naked leg fails",
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let (leg, reason) = denied_leg(&mut c);
    assert!(
        leg == leg1.as_str()
            && reason == lane(vike_model::RefusalOrderDenial::InsufficientMargin).error_code(),
        "the leg must fail the margin check against the foreign position, got: {leg} {reason:?}"
    );
}

/// **What a resting order committed, a combo cannot spend again.** Equity 1000, 100% initial margin, marks 100. A
/// resting limit BUY 7 at 100 on a third symbol commits 700, so 300 is free, and the combo needs 200 a
/// leg. Sent as plain orders the first leg fits (200 of 300) and the second is refused (100 free). The
/// combo saw 1000 free and went out whole, the opposite of `check_combo`'s own rule ("a combo must never
/// pass a gate its naked legs would fail").
#[test]
fn a_resting_order_commits_the_margin_a_combo_is_admitted_against() {
    let legs = combo_spec(1.0).legs;
    let core = |resting: bool| {
        let mut c = test_core();
        c.hot.engine.equity_seed = 1000.0;
        for leg in &legs {
            c.hot
                .engine
                .gate
                .limits
                .symbol_rows
                .set_initial_margin(vike_marketdata::Symbol::new(&leg.symbol), 1.0);
        }
        mark_combo_legs(&mut c, 100.0);
        c.hot.engine.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "FOREIGN"),
            100.0,
            0,
        );
        if resting {
            c.apply_intent(OrderIntent::Submit(Box::new(limit_buy("resting", "FOREIGN", 7.0))), 0);
            assert_eq!(c.hot.engine.client.submissions.len(), 1, "precondition: the limit rests");
        }
        c
    };

    let mut naked = core(true);
    for (i, leg) in legs.iter().enumerate() {
        let order_client_id = format!("naked-{i}");
        naked.apply_intent(
            OrderIntent::Submit(Box::new(limit_buy(&order_client_id, &leg.symbol, 2.0))),
            0,
        );
    }
    let sent: Vec<String> = naked
        .hot
        .engine
        .client
        .submissions
        .iter()
        .map(|s| vike_order_sessions::test_support::name(s.order_client_id).to_string())
        .collect();
    assert_eq!(sent, ["resting", "naked-0"], "precondition: the second naked leg is refused");

    let mut combo = core(true);
    let order_client_ids = combo.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert_eq!(
        combo.hot.engine.client.submissions.len(),
        1,
        "300 is free and the two legs need 400: the combo must stay off the wire: {:?}",
        combo.hot.recent.back()
    );
    assert_denied_combo(&combo, &order_client_ids, "the combo fails where its naked legs fail");
    let (leg, reason) = denied_leg(&mut combo);
    assert!(
        leg == legs[1].symbol.as_str()
            && reason == lane(vike_model::RefusalOrderDenial::InsufficientMargin).error_code(),
        "the second leg breaks the budget, got: {leg} {reason:?}"
    );

    // Nothing resting: 400 of 1000, admitted, so the denial above is the resting order's doing.
    let mut quiet = core(false);
    assert_eq!(quiet.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload).len(), 1);
    assert_eq!(quiet.hot.engine.client.submissions.len(), 1, "{:?}", quiet.hot.recent.back());
}

/// **A leg sees a hedge bucket as the plain order does** (`Engine::gate_position_size`). Long 5 in
/// the LONG bucket of the first leg, mark 100, `max_total_exposure` 600: a plain BUY 2 projects 7 x 100 = 700
/// and is refused. The leg read the BOTH bucket, saw flat, projected 2 x 100 = 200 and went out.
#[test]
fn a_combo_leg_is_judged_on_the_hedge_bucket_a_plain_order_is() {
    let legs = combo_spec(1.0).legs;
    let core = || {
        let mut c = test_core();
        c.hot.engine.gate.limits.max_total_exposure = Some(600.0);
        mark_combo_legs(&mut c, 100.0);
        c.hot.engine.account.positions.insert(
            (vike_model::InstrumentKey::new(Venue::Sim, &legs[0].symbol), PositionSide::Long),
            vike_execution::PositionEntry { size: 5.0, average_price: 100.0, ..Default::default() },
        );
        c
    };

    let mut naked = core();
    naked.apply_intent(OrderIntent::Submit(Box::new(limit_buy("naked", &legs[0].symbol, 2.0))), 0);
    assert!(
        naked.hot.engine.client.submissions.is_empty(),
        "precondition: the naked leg is refused"
    );

    let mut combo = core();
    let order_client_ids = combo.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert!(
        combo.hot.engine.client.submissions.is_empty(),
        "long 5 plus 2 projects 700 over a ceiling of 600: {:?}",
        combo.hot.recent.back()
    );
    assert_denied_combo(&combo, &order_client_ids, "the combo fails where its naked leg fails");
    let (leg, reason) = denied_leg(&mut combo);
    assert!(
        leg == legs[0].symbol.as_str()
            && reason == lane(vike_model::RefusalOrderDenial::OverMaxExposure).error_code(),
        "the first leg trips the exposure cap, got: {leg} {reason:?}"
    );
}

/// **A RESTING COMBO COMMITS ITS LEGS** to both live-order walks (`Engine::live_order_margin`, and
/// `live_order_notional` under `resolved_account_exposure_excluding`). The registry's copy of a combo has an
/// EMPTY symbol (`vike_model::build_combo`), so both walks priced "": the margin walk skipped it and it committed
/// nothing, and the exposure walk fell back to the combo's own price, the SIGNED net, negative for this credit
/// spread, so the sum was infinite and `max_account_exposure` refused every order but a covered reduce
/// (`account-exposure-unpriced`). The spread bought 2 with both legs at 100: 200 a leg, 400 of margin at 100 % initial margin
/// and 400 of exposure.
#[test]
fn a_resting_combo_commits_its_legs_margin_and_exposure() {
    let resting = |arm: fn(&mut RiskLimits)| {
        let mut c = test_core();
        arm(&mut c.hot.engine.gate.limits);
        c.hot.engine.equity_seed = 1000.0;
        mark_combo_legs(&mut c, 100.0);
        c.hot.engine.account.set_mark_from(
            vike_model::Venue::Sim,
            "BTCUSDT",
            100.0,
            MarkSource::VenueMark,
            0,
        );
        c.hot.engine.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            100.0,
            0,
        );
        assert_eq!(c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload).len(), 1);
        assert_eq!(
            c.hot.engine.client.submissions.len(),
            1,
            "the combo rests: {:?}",
            c.hot.recent.back()
        );
        c
    };
    // A plain limit BUY at 100 through the engine's own gate; the denial reason, if any.
    let plain =
        |c: &mut CoreThread<RecordingClient<OrderSessions>>, order_client_id: &str, qty: f64| {
            let mut outbox = vike_execution::EventBusOutbox::default();
            c.hot.engine.submit_order(&limit_buy(order_client_id, "BTCUSDT", qty), 8, &mut outbox);
            vike_execution::testing::denied_reason(&outbox)
        };

    // MARGIN: equity 1000, 100 % initial margin. The legs commit 400, so 600 is free.
    let mut c = resting(|l| l.initial_margin_requirement = Some(1.0));
    let config = c.hot.engine.price_config;
    assert_eq!(
        c.hot.engine.live_order_margin(
            &config,
            1.0,
            &vike_model::orders::client_id::OrderIdKey::EMPTY
        ),
        400.0,
        "each leg at its own price"
    );
    assert_eq!(plain(&mut c, "p7", 7.0).as_deref(), Some("insufficient-margin"), "700 > 600");
    assert_eq!(plain(&mut c, "p5", 5.0), None, "500 <= 600");

    // EXPOSURE: ceiling 1000. The legs count 400, not infinity.
    let mut c = resting(|l| l.max_account_exposure = Some(1000.0));
    let config = c.hot.engine.price_config;
    assert_eq!(
        c.hot.engine.resolved_account_exposure_excluding(
            "BTCUSDT",
            &vike_model::orders::client_id::OrderIdKey::EMPTY,
            &config
        ),
        400.0
    );
    assert_eq!(plain(&mut c, "p5", 5.0), None, "400 + 500 <= 1000");
    let reason = plain(&mut c, "p2", 2.0).expect("400 + 500 + 200 > 1000");
    assert!(reason.contains("projected 1100.00"), "{reason}");
}

/// A plain limit BUY at 100 on the `test_core` venue.
fn limit_buy(order_client_id: &str, symbol: &str, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    }
}

/// MAJOR-3 (the liquidation law's partition in the COMBO leg baseline): an ISOLATED open
/// position is backed by its own walled-off wallet, not the shared equity the combo is
/// admitted against, so it must no longer inflate the per-leg `margin_used` baseline. The
/// scenario is the test above with FOREIGN flipped Isolated: counted (the old fold) it
/// spoke for 900 of the 1000 equity and DENIED the combo; excluded, the combo fits with
/// room to spare and is ADMITTED. Cross books are untouched (the test above still denies).
#[test]
fn combo_margin_baseline_excludes_isolated_positions() {
    let mut c = test_core();
    c.hot.engine.equity_seed = 1000.0;
    for leg in combo_spec(1.0).legs {
        c.hot
            .engine
            .gate
            .limits
            .symbol_rows
            .set_initial_margin(vike_marketdata::Symbol::new(&leg.symbol), 1.0);
    }
    mark_combo_legs(&mut c, 100.0);
    // the SAME foreign position as the consistency test above — 9 × 100 × 1.0 = 900 if
    // counted — but ISOLATED with its own wallet: it never consumes the shared equity.
    c.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Sim, "FOREIGN"), PositionSide::Both),
        vike_execution::PositionEntry {
            size: 9.0,
            average_price: 100.0,
            margin_mode: vike_model::MarginMode::Isolated,
            isolated_margin: Some(900.0),
            lot: None,
        },
    );
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "FOREIGN",
        100.0,
        MarkSource::VenueMark,
        0,
    );

    // both legs need 2 × 100 × 1.0 = 200 each; baseline 0 + accumulation 200 → 400 of the
    // 1000 equity → ADMITTED. (Counted at 900, leg 1 alone would already fail: 100 free.)
    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert_eq!(
        order_client_ids.len(),
        1,
        "an isolated position must not consume the combo's shared margin baseline: {:?}",
        c.hot.recent.back()
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the admitted combo reaches the venue");
}

/// The combo twin of #550's `gate_exposure_reads_the_resolver_not_the_stale_mark`: a combo
/// leg's projected-exposure REFERENCE used to be the raw `Account.marks` scalar (`mark_of`),
/// while the SAME crossing's per-leg equity/margin were already resolver-priced. That split let
/// a stale-LOW scalar UNDER-measure a leg's projected exposure and admit a combo the fresh
/// board denies — the risk-unsafe direction, and exactly what the single-order gate closed. The
/// reference now shares the resolver, so the whole crossing speaks ONE price. Long 10 on the
/// FIRST leg, board fresh at 200, stale `Account.marks` at 100, `max_total_exposure` 2500: a
/// combo buy 3 projects (10+3)·200 = 2600 > 2500 on that leg → DENY. Under the split basis it
/// was (10+3)·100 = 1300 → admitted.
#[test]
fn combo_exposure_reads_the_resolver_not_the_stale_mark() {
    let mut c = test_core();
    c.hot.engine.gate.limits.max_total_exposure = Some(2500.0);
    let legs = combo_spec(1.0).legs;
    // pre-existing long on the FIRST leg — the one the exposure cap will trip
    c.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(Venue::Sim, &legs[0].symbol), PositionSide::Both),
        vike_execution::PositionEntry { size: 10.0, average_price: 100.0, ..Default::default() },
    );
    // stale-LOW scalar vs fresh-HIGH board, on BOTH legs (the second leg must also price, or it
    // would `no-mark`-deny under the OLD basis and mask the real verdict)
    for leg in &legs {
        c.hot.engine.account.set_mark_from(
            vike_model::Venue::Sim,
            &leg.symbol,
            100.0,
            MarkSource::VenueMark,
            0,
        );
        c.hot.engine.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, &leg.symbol),
            200.0,
            1,
        );
    }

    let order_client_ids = c.lower_combo(combo_spec(3.0), 7, true, EngineRoute::Payload);

    assert_denied_combo(
        &c,
        &order_client_ids,
        "a fresh board must not be under-measured by a stale mark",
    );
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let (leg, reason) = denied_leg(&mut c);
    assert!(
        leg == legs[0].symbol.as_str()
            && reason == lane(vike_model::RefusalOrderDenial::OverMaxExposure).error_code(),
        "the first leg must trip the resolver-priced exposure cap, got: {leg} {reason:?}"
    );
}

/// Stated as the invariant: the combo exposure verdict is a function of the RESOLVED price
/// alone — three wildly different `Account.marks` scalars over ONE fresh board all reach the
/// identical DENY, so the raw scalar is no longer an input (the combo twin of
/// `the_notional_lane_verdict_is_independent_of_the_mark_scalar`). Under the split basis, stale
/// 0 and 100 ADMITTED while stale 5_000 denied — the verdict tracked the scalar, not the board.
#[test]
fn the_combo_exposure_verdict_is_independent_of_the_mark_scalar() {
    for stale in [0.0, 100.0, 5_000.0] {
        let mut c = test_core();
        c.hot.engine.gate.limits.max_total_exposure = Some(2500.0);
        let legs = combo_spec(1.0).legs;
        c.hot.engine.account.positions.insert(
            (vike_model::InstrumentKey::new(Venue::Sim, &legs[0].symbol), PositionSide::Both),
            vike_execution::PositionEntry {
                size: 10.0,
                average_price: 100.0,
                ..Default::default()
            },
        );
        for leg in &legs {
            c.hot.engine.account.set_mark_from(
                vike_model::Venue::Sim,
                &leg.symbol,
                stale,
                MarkSource::VenueMark,
                0,
            );
            c.hot.engine.price_board.set_mark(
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, &leg.symbol),
                200.0,
                1,
            );
        }

        let order_client_ids = c.lower_combo(combo_spec(3.0), 7, true, EngineRoute::Payload);

        assert_denied_combo(
            &c,
            &order_client_ids,
            &format!("stale scalar {stale} changed the verdict"),
        );
        assert!(
            c.hot.engine.client.submissions.is_empty(),
            "stale scalar {stale} changed a resolver-priced combo exposure verdict"
        );
        let (_, reason) = denied_leg(&mut c);
        assert_eq!(
            reason,
            lane(vike_model::RefusalOrderDenial::OverMaxExposure).error_code(),
            "stale {stale}: expected the board-priced exposure DENY, got: {reason:?}"
        );
    }
}

/// **Verb row 10 at the core** (RISK-10): a combo leg's open-position counts hold the combo's OTHER legs (the per-leg
/// gather in `crates/vike-core/src/runtime/cold/combo.rs`), so a two-leg combo needs two free slots, not one each.
/// The control: the same combo with both slots free is admitted.
#[test]
fn a_combo_leg_counts_the_combos_other_legs() {
    let combo_with = |held: bool| {
        let mut c = test_core();
        mark_combo_legs(&mut c, 100.0);
        c.hot.engine.gate.limits.open_positions_max = Some(2);
        if held {
            c.hot.engine.account.positions.insert(
                (vike_model::InstrumentKey::new(Venue::Sim, "ETHUSDT"), PositionSide::Both),
                vike_execution::PositionEntry { size: 1.0, ..Default::default() },
            );
        }
        let order_client_ids = c.lower_combo(combo_spec(1.0), 7, true, EngineRoute::Payload);
        (c, order_client_ids)
    };
    let (c, order_client_ids) = combo_with(false);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "two free slots: {order_client_ids:?}");

    let (mut c, order_client_ids) = combo_with(true);
    assert_denied_combo(&c, &order_client_ids, "one free slot for two legs");
    let (_, reason) = denied_leg(&mut c);
    assert_eq!(
        reason.id,
        lane(vike_model::RefusalOrderDenial::OverOpenPositions).error_code().id,
        "{reason:?}"
    );
}
