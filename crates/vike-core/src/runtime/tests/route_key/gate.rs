//! Inertness, the two-accounts-one-venue gate, and the reconcile round trip (residual 1).

use super::*;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

// -------------------------------------------------------------------------------------------
// INERTNESS — the single-account shape is untouched.
// -------------------------------------------------------------------------------------------

/// With one account per venue — every configuration this workspace actually builds — the routing
/// key IS the canonical venue, so every venue-tagged payload resolves exactly the engine it always
/// did. Driven over a multi-venue core shaped like `vike_tradehub_core::assemble_runtime`'s. Being exhaustive over the
/// venues `vike_tradehub_core::wired_markets` returns would be a layer inversion here, so the roster is spelled
/// as the canonical `vike_model::VENUES` set this core is built from.
#[test]
fn one_account_per_venue_routes_by_the_canonical_venue_exactly_as_before() {
    let venues = [Venue::Binance, Venue::Bybit, Venue::Okx, Venue::Deribit, Venue::Hyperliquid];
    let (first, rest) = venues.split_first().expect("non-empty");
    let core = core_of(
        engine(*first, first.word(), SYMBOL),
        rest.iter().map(|v| (0.0, engine(*v, v.word(), SYMBOL))).collect(),
        CoreConfig::default(),
    );

    for (i, venue) in venues.iter().enumerate() {
        let v = venue.word();
        assert_eq!(
            core.engine(i).route_key,
            vike_execution::testing::account_key(v),
            "{v}: single-account shape"
        );
        assert_eq!(
            core.engine_index_for_sole_account_of(*venue),
            Some(i),
            "{v} must resolve its own engine at index {i}"
        );
        // …and the payload every lane actually sends still lands there.
        assert_eq!(
            core.route_event(&fill(v, "t", 1.0)),
            Some(i),
            "{v}: a fill routes to its own engine"
        );
    }
    // a word off the roster is read as the off-roster venue, which no engine here runs
    assert_eq!(
        core.engine_index_for_sole_account_of(Venue::User),
        None,
        "an unknown key is still a miss, not a silent primary"
    );
}

// -------------------------------------------------------------------------------------------
// THE GATE — two accounts, one canonical venue.
// -------------------------------------------------------------------------------------------

/// THE PREMISE, stated on the engines themselves: both declare the SAME canonical venue and
/// DIFFERENT routing keys. Keyed on the construction, not on the routing result, so it cannot go
/// vacuous if routing regresses.
#[test]
fn the_two_engines_share_a_canonical_venue_and_differ_only_in_route_key() {
    let core = two_accounts_of_one_venue();
    assert_eq!(core.engine(0).venue, core.engine(1).venue, "one exchange");
    assert_eq!(core.engine(0).venue, CANON);
    assert_ne!(core.engine(0).route_key, core.engine(1).route_key, "two accounts");
    // The old single-field spelling is exactly this configuration collapsed, which is why it could
    // not work: on `venue` alone the two engines are indistinguishable.
    assert!(
        !vike_model::VENUES.contains(&ACCOUNT_B),
        "the second account's key is deliberately NOT a roster id — putting it on `venue` is the \
         trap this split exists to make impossible"
    );
}

/// THE GATE. Each account's fill routes to ITS OWN engine, and lands in ITS OWN book. Production
/// never constructs this — `crates/vike-venues/src/venue_wiring.rs`'s `VENUE_WIRING` has one row per venue and `the_wiring_table_is_roster_complete` enforces
/// that — which is exactly why it has to be constructed here: it is the whole point of the change,
/// and nothing else in the tree can demonstrate it.
#[test]
fn two_accounts_of_one_venue_each_route_to_their_own_engine() {
    let mut core = two_accounts_of_one_venue();

    assert_eq!(
        core.engine_index_for_route_key(vike_execution::testing::account_key(ACCOUNT_A)),
        Some(0),
        "account A is the primary"
    );
    assert_eq!(
        core.engine_index_for_route_key(vike_execution::testing::account_key(ACCOUNT_B)),
        Some(1),
        "account B is the extra"
    );

    // ⚠ ACCOUNT_A's key IS the canonical venue (that is what a DEFAULT account's route key is), so
    // an order-client-id-less payload labelled with it is indistinguishable from a bare venue-tagged one — and
    // since §5.4 that is UNATTRIBUTED on a venue with two accounts rather than folded into the
    // default book. Naming the order is what makes it routable, which is exactly what production
    // does: `apply_intent_routed` records the index in `order_client_id_venue` at every submit.
    let mut a = fill(ACCOUNT_A, "a-1", 3.0);
    if let Event::Fill(f) = &mut a {
        f.order_client_id = key("ours-on-a");
    }
    core.set_row_of_name(&oid("ours-on-a"), 0);
    assert_eq!(core.route_event(&a), Some(0));
    // ACCOUNT_B's key names ONE engine outright (above), and an event cannot name it as its venue: an event's venue
    // is typed, and the key word is no venue
    assert_eq!(
        vike_model::Venue::from_word(ACCOUNT_B),
        None,
        "…and no event's venue can be ACCOUNT_B's key"
    );
    // Account B's book is the canonical venue's (an account's venue is a `Venue`), so its fill names its order
    // the way production's does, and carries the venue.
    let mut b = fill(CANON.word(), "b-1", 7.0);
    if let Event::Fill(f) = &mut b {
        f.order_client_id = key("ours-on-b");
    }
    core.set_row_of_name(&oid("ours-on-b"), 1);
    assert_eq!(core.route_event(&b), Some(1));

    // …and fold each through the runtime's own publish path, exactly as the `Ingest::Event` arm
    // does. A book, not an index, is what the bug actually corrupted.
    let (index_a, index_b) =
        (core.route_event(&a).expect("attributed"), core.route_event(&b).expect("attributed"));
    core.publish_to(index_a, a);
    core.publish_to(index_b, b);

    assert_eq!(
        held(&core, 0, CANON.word()),
        3.0,
        "account A holds its own fill, and not account B's"
    );
    assert_eq!(
        held(&core, 1, CANON.word()),
        7.0,
        "account B holds its own fill, and not account A's"
    );
}

/// A commission ADJUSTMENT (`Event::CommissionCorrection`) names its order like a fill, so it follows the same rungs: its order client id
/// finds the engine the order was placed on whatever the venue string says, and one that names no order of ours on a
/// venue with two accounts is refused as unattributed, not folded into the default book (the engine would drop it
/// for want of the fill, but the refusal says so).
#[test]
fn a_commission_correction_routes_by_its_order_client_id_and_an_unattributable_one_is_refused() {
    let mut core = two_accounts_of_one_venue();
    let adjustment = |order_client_id: &str| {
        Event::CommissionCorrection(vike_model::events::CommissionCorrectionEvent {
            trade_id: TradeId::from("t-1"),
            order_client_id: key(order_client_id),
            venue: CANON,
            symbol: SYMBOL.into(),
            last_price: 100.0,
            extra_commission: 1.0,
            commission_asset: None,
            timestamp: 0,
        })
    };
    core.set_row_of_name(&oid("ours-on-a"), 0);
    core.set_row_of_name(&oid("ours-on-b"), 1);
    assert_eq!(core.route_event(&adjustment("ours-on-a")), Some(0));
    assert_eq!(
        core.route_event(&adjustment("ours-on-b")),
        Some(1),
        "its order client id names the engine"
    );
    assert_eq!(
        core.route_event(&adjustment("nobody")),
        None,
        "no order of ours and an ambiguous symbol: unattributed, like a foreign fill"
    );
}

/// THE NEGATIVE CONTROL — what the OLD behaviour was, reproduced by collapsing the two route keys
/// back together. The second engine becomes unreachable and BOTH accounts' fills fold into the
/// primary's book, which is the failure the split removes.
///
/// This is what makes the gate above non-vacuous: it proves the harness can SEE the bug, so a pass
/// there is a real verdict rather than a routing that happens to answer 0 and 1 for other reasons.
#[test]
fn collapsing_the_route_keys_reproduces_the_unreachable_second_engine() {
    // Both engines keyed ACCOUNT_A — i.e. the single-field world, where `venue` was the router.
    let mut core = core_of(
        engine(CANON, ACCOUNT_A, SYMBOL),
        vec![(0.0, engine(CANON, ACCOUNT_A, SYMBOL))],
        CoreConfig::default(),
    );

    assert_eq!(
        core.engine_index_for_route_key(vike_execution::testing::account_key(ACCOUNT_A)),
        Some(0),
        "the primary answers first and the extra can never be reached"
    );

    // Each account's own order still finds its own book — that is what `order_client_id_venue` is for, and it
    // is the half the collapse cannot take away.
    let mut a = fill(ACCOUNT_A, "a-1", 3.0);
    if let Event::Fill(f) = &mut a {
        f.order_client_id = key("ours-on-a");
    }
    core.set_row_of_name(&oid("ours-on-a"), 0);
    let mut b = fill(ACCOUNT_A, "b-1", 7.0);
    if let Event::Fill(f) = &mut b {
        f.order_client_id = key("ours-on-b");
    }
    core.set_row_of_name(&oid("ours-on-b"), 1);
    let (index_a, index_b) =
        (core.route_event(&a).expect("attributed"), core.route_event(&b).expect("attributed"));
    assert_eq!(
        (index_a, index_b),
        (0, 1),
        "a NAMED order routes by its order client id whatever the keys say"
    );
    core.publish_to(index_a, a);
    core.publish_to(index_b, b);
    assert_eq!(held(&core, 0, ACCOUNT_A), 3.0);
    assert_eq!(held(&core, 1, ACCOUNT_A), 7.0);

    // …and the collapse's real cost, which §5.4 turned from a silent misroute into a refusal: an
    // UNNAMED fill can no longer be attributed to either engine, so neither book moves. Before
    // §5.4 both of these folded into the primary's book (3 + 7 in one ledger) — that is the
    // behaviour this negative control used to pin, and closing it is the point of Stage 1.
    let c = fill(ACCOUNT_A, "c-1", 11.0);
    assert_eq!(core.route_event(&c), None, "two engines, one key, no order named: unattributed");
    assert_eq!(held(&core, 0, ACCOUNT_A), 3.0, "…and nothing was folded anywhere");
    assert_eq!(held(&core, 1, ACCOUNT_A), 7.0);
}

/// The capability plane is untouched by any of this: both engines resolve the REAL row, because
/// every table is keyed on `venue` and the account distinction went on `route_key`. The exhaustive
/// form over `vike_model::VENUES` lives in `crates/vike-execution/tests/engine/route_key.rs`; this is
/// the tie proving it still holds for an engine assembled into a running core.
#[test]
fn both_accounts_still_resolve_the_real_venue_row() {
    let core = two_accounts_of_one_venue();
    for index in [0, 1] {
        assert_eq!(
            vike_venues::capabilities_for(core.engine(index).venue),
            vike_venues::capabilities_for(CANON)
        );
        assert_ne!(
            vike_venues::capabilities_for(core.engine(index).venue),
            vike_venues::VenueCapabilities::UNSUPPORTED
        );
        assert_eq!(
            vike_venues::modify_semantics(core.engine(index).venue),
            vike_venues::modify_semantics(CANON),
        );
    }
    assert_eq!(
        vike_model::Venue::from_word(ACCOUNT_B),
        None,
        "…while the routing key itself names no venue, which is why no table can be asked with it"
    );
}

// -------------------------------------------------------------------------------------------
// RESIDUAL 1 — the RECONCILE round trip: canonical goes out, routing comes back in.
//
// `ReconcileReports` used to carry ONE venue string, and `CoreThread::reconcile_reports` answered
// two questions from it: which engine's `local_view` this pass diffs against and whose book its
// synthesized events fold into (ROUTING), and what to call the venue in every note, log line and
// held-alert identity (CANONICAL). It then STORED that one string on `ReconcileHeldAlert` and routed
// on it again in `confirm_reconcile`, minutes later, when an operator approved the held events — so
// the crossing outlived the pass that made it.
//
// The tests below drive both legs with the two facts DIFFERENT, which is the only configuration
// that can tell them apart.
// -------------------------------------------------------------------------------------------

/// A venue FILL REPORT for [`CANON`] that local state has never folded — a `MissingFill`.
///
/// ⚠ Its `venue` is the CANONICAL id, never a route key, because that is what a venue adapter
/// mints. That asymmetry is the residual in one line: the REPORTS are canonical, the ROUTING is
/// per-account, and one field cannot be both.
fn missing_fill_report(trade_id: &'static str, qty: f64) -> vike_model::FillReport {
    vike_model::FillReport {
        venue: CANON,
        symbol: SYMBOL.into(),
        trade_id: trade_id.into(),
        venue_order_id: "v9".into(),
        order_client_id: None, // external order — no local order client id
        side: 1,
        last_qty: qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Taker,
        timestamp: 5,
    }
}

/// `reports` as two passes in a row: a divergence is held or folded only on its second (decision 0043 as
/// amended 2026-11-21).
fn pass_twice(core: &mut CoreThread<RecordingClient<OrderSessions>>, reports: ReconcileReports) {
    core.reconcile_reports(reports.clone());
    core.reconcile_reports(reports);
}

fn reports_for(
    route_key: Option<&str>,
    policy: vike_execution::recon::ReconcilePolicy,
    fills: Vec<vike_model::FillReport>,
) -> ReconcileReports {
    ReconcileReports {
        venue: CANON,
        since: 0,
        orders: Vec::new(),
        fills,
        positions: Vec::new(),
        policy,
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: route_key.map(vike_execution::testing::account_key),
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }
}

/// THE PREMISE for both legs, keyed on the CONSTRUCTION rather than on any routing result, so it
/// cannot go vacuous if routing regresses: the two engines are one exchange and two accounts, both
/// books are addressable under the same canonical position key, and the second account's routing
/// key is deliberately not a roster id.
#[test]
fn the_reconcile_harness_is_two_accounts_of_one_exchange() {
    let core = two_accounts_on_one_symbol();
    assert_eq!(core.engine(0).venue, core.engine(1).venue, "one exchange");
    assert_eq!(core.engine(0).venue, CANON);
    assert_ne!(core.engine(0).route_key, core.engine(1).route_key, "two accounts");
    assert_eq!(
        core.engine(0).account.venue,
        core.engine(1).account.venue,
        "one position-key namespace"
    );
    assert!(!vike_model::VENUES.contains(&ACCOUNT_B), "the routing key is not a roster id");
}

/// LEG 1 — the pass. A reconcile pass whose ROUTE KEY names account B folds its synthesized fill
/// into B's book and leaves A flat, while the pass's `venue` (the canonical id every report row
/// carries, and the key the manager's health probe is looked up under) stays `"binance"`.
///
/// Fold this pass by `venue` instead — the pre-fix spelling, and the only spelling the payload used
/// to allow — and it resolves account A: A's local view is what B's venue reports get diffed
/// against, and B's venue truth lands in A's book. Under `hybrid` that is not a
/// display bug, it is `PositionDrift` rewriting one account's size onto the other's number and
/// booking realized PnL at the other's average price.
#[test]
fn a_reconcile_pass_folds_into_the_engine_its_route_key_names() {
    let mut core = two_accounts_on_one_symbol();
    pass_twice(
        &mut core,
        reports_for(
            Some(ACCOUNT_B),
            vike_execution::recon::ReconcilePolicy::default(), // Synthesize everything — the fill folds
            vec![missing_fill_report("t-b", 7.0)],
        ),
    );

    assert_eq!(held(&core, 1, CANON.word()), 7.0, "account B folded its own venue's fill");
    assert_eq!(
        held(&core, 0, CANON.word()),
        0.0,
        "account A must not have folded account B's fill — this is the reconcile round trip"
    );
}

/// LEG 2 — THE DECISIVE ONE. The confirm. A QUARANTINED divergence is held across time and folded
/// only when an operator approves it, and `confirm_reconcile` re-resolves the engine from the held
/// record. So the pass's routing decision has to be STORED, and stored as a route key: a held row
/// keyed by canonical venue alone would send operator-approved fills into the first account of the
/// exchange, whichever account raised them.
#[test]
fn an_operator_confirm_folds_into_the_engine_the_raising_pass_routed_to() {
    let mut core = two_accounts_on_one_symbol();
    let quarantine = vike_execution::recon::ReconcilePolicy {
        default: vike_execution::recon::ReconcileMode::Quarantine,
        ..Default::default()
    };
    pass_twice(
        &mut core,
        reports_for(Some(ACCOUNT_B), quarantine, vec![missing_fill_report("t-b", 7.0)]),
    );

    // Held, not folded — the precondition that makes the confirm the thing under test.
    assert_eq!(core.cold.reconcile_alerts.len(), 1, "the divergence must be HELD for an operator");
    assert_eq!(held(&core, 0, CANON.word()), 0.0, "nothing folds before the confirm");
    assert_eq!(held(&core, 1, CANON.word()), 0.0, "…in either book");
    let (&id, alert) = core.cold.reconcile_alerts.first().expect("one held alert");
    assert_eq!(alert.venue, CANON, "the operator-facing label is the exchange");
    assert_eq!(
        alert.route_key,
        vike_execution::testing::account_key(ACCOUNT_B),
        "…and the stored routing decision is the account"
    );

    core.confirm_reconcile(id);

    assert_eq!(held(&core, 1, CANON.word()), 7.0, "the confirmed events fold into account B");
    assert_eq!(
        held(&core, 0, CANON.word()),
        0.0,
        "…and NOT into account A, which is the engine `held.venue` would have resolved"
    );
}

/// THE NEGATIVE CONTROL for both legs — what the pre-fix behaviour was, reproduced by spelling the
/// pass the only way the old payload could: routed by the canonical venue. Both accounts' passes
/// then resolve account A, so account B is unreachable for reconcile entirely and its venue truth
/// folds into A's book.
///
/// This is what makes the two gates above non-vacuous: it proves the harness can SEE the failure,
/// so a pass there is a verdict rather than two books that happen to differ for other reasons.
#[test]
fn routing_a_reconcile_pass_by_its_canonical_venue_reaches_only_the_first_account() {
    let mut core = two_accounts_on_one_symbol();
    // `Some(CANON)` is what a payload carrying ONE venue string could say — and what
    // `route_key: None` means for a single-account mount, which is why `None` is inert THERE.
    //
    // ⚠ It has to be spelled `Some` here, and that is not a stylistic choice: on this two-account
    // core a `None` is now REFUSED outright (`CoreThread::reconcile_reports`' Class E arm — a pass
    // that cannot say which account it read is not folded against the venue's default), so it
    // would fold nothing and this negative control would stop demonstrating the misroute it
    // exists to demonstrate. `Some(CANON)` reproduces the pre-fix BEHAVIOUR — account A's engine
    // resolved for a pass about account B — without asking the refusal about it.
    pass_twice(
        &mut core,
        reports_for(
            Some(CANON.word()),
            vike_execution::recon::ReconcilePolicy::default(),
            vec![missing_fill_report("t-b", 7.0)],
        ),
    );
    assert_eq!(
        held(&core, 0, CANON.word()),
        7.0,
        "account A folded a pass that was about account B"
    );
    assert_eq!(held(&core, 1, CANON.word()), 0.0, "account B folded nothing and is unreachable");
}

/// INERTNESS. `route_key: None` — what a venue with ONE account still sends, and what every
/// journal written before the field existed decodes to — routes to that sole account, i.e. exactly
/// where the one-field payload routed. Driven over the SINGLE-account shape, so it is the
/// byte-identical claim and not a two-account convenience.
///
/// ⚠ "what every producer in this tree sends" is what this said, and it stopped being true when
/// the reconcile manager learned to stamp a labelled account's route key. What survives — and is
/// the whole of what a running deployment depends on — is that a venue with one account is
/// unchanged. On a venue with SEVERAL, a `None` is refused rather than routed; see
/// `crates/vike-tradehub-core/tests/recon/reconcile_per_account.rs`'s
/// `a_pass_that_names_no_account_is_refused_where_the_venue_has_several` for that half.
#[test]
fn an_absent_route_key_routes_exactly_where_the_single_field_payload_did() {
    let mut core = core_of(
        engine_with_account_venue(CANON, ACCOUNT_A, CANON, SYMBOL),
        Vec::new(),
        CoreConfig::default(),
    );
    pass_twice(
        &mut core,
        reports_for(
            None,
            vike_execution::recon::ReconcilePolicy::default(),
            vec![missing_fill_report("t-a", 3.0)],
        ),
    );
    assert_eq!(held(&core, 0, CANON.word()), 3.0, "the sole account folded its own pass");
}
