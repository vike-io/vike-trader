//! The scope of a pass is what the client READS, not what the engine serves.

use super::*;
use crate::runtime::test_support::{said_note, sampled};

// ---- the scope of a pass is what the client READS, not what the engine serves ----------------------

/// The symbol the engine below ADMITTED on demand (decision 0173): the engine serves it, the
/// ownership file remembers a restored order on it, and whether the venue's reports span it is the
/// client's to say (`ReconcileReports::admitted_symbols`).
const ETH: &str = "ETHUSDT";

/// Boot 2 whose engine admitted [`ETH`] and whose one restored order rests there.
fn restart_on_admitted_eth(dir: &Scratch, nb: &NextQuote, events: &Events) -> Core {
    let mut core = restart(dir, nb, events);
    let outcome = core.hot.engine.admit_symbol(&vike_execution::SymbolAdmission {
        route_key: vike_execution::testing::account_key("sim"),
        symbol: ETH.into(),
        grid: vike_model::SymbolGrid {
            tick_size: Some(0.01),
            lot_size: Some(0.001),
            ..Default::default()
        },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    });
    assert!(matches!(outcome, vike_execution::AdmitOutcome::Admitted), "{outcome:?}");
    core.cold.restored_orders.with(&mut core.rare, |o| {
        for (entry, _) in o.values_mut() {
            entry.symbol = Some(ETH.into());
        }
    });
    core
}

/// The venue's open-order row for `order_client_id` on [`ETH`].
fn eth_report(order_client_id: &OrderClientId) -> OrderStatusReport {
    OrderStatusReport { symbol: ETH.into(), ..report(order_client_id, OrderStatus::Accepted) }
}

/// One pass whose client says it was told `admitted` (`None`: it keeps no list).
fn run_told(core: &mut Core, admitted: Option<&[&str]>, orders: Vec<OrderStatusReport>) {
    let pass = ReconcileReports {
        admitted_symbols: admitted.map(|l| l.iter().map(ToString::to_string).collect()),
        lists_trigger_orders: false,
        ..pass_for("sim", None, orders, Vec::new())
    };
    core.reconcile_reports(pass);
    core.dispatch_applied_fills();
}

/// How many restore notes say `order_client_id` is HELD for a symbol the client was not told about.
fn unread_notes(core: &Core, order_client_id: &OrderClientId) -> usize {
    said_note(core, NoteCoreRestoreId::HeldUnread.word())
        .iter()
        .filter(|code| sampled(code, "orders").iter().any(|o| o == order_client_id.as_str()))
        .count()
}

/// `stage_unproven` — **`OrderStageRestore::Unproven`: a pass that does not list a mounted order makes it unproven**,
/// stamped with the core clock and no quiet pass yet, said in one note. A second silent pass counts a quiet pass and
/// says nothing more; a pass whose client was not told its symbol says so once and leaves the step and its count as
/// they were; the quiet passes past the span prove it gone, and its mount hears the restore's `Canceled`.
#[test]
fn stage_unproven() {
    let dir = Scratch::reserved("vco-restore-stage-unproven");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);
    let now = core.hot.config.clock.now_ms();
    let unproven_notes = |core: &Core| said_note(core, NoteCoreRestoreId::Unproven.word()).len();

    run_told(&mut core, Some(&[ETH]), Vec::new());
    let first = core.unproven_named(&order_client_id).copied();
    assert!(
        matches!(first, Some(OrderStageRestore::Unproven { first_ms, quiet: 0, .. }) if first_ms == now),
        "{first:?}"
    );
    assert_eq!(unproven_notes(&core), 1, "one note names it: {:?}", core.cold.recent_notes);

    run_told(&mut core, Some(&[ETH]), Vec::new());
    let quiet_one = |core: &Core| {
        matches!(
            core.unproven_named(&order_client_id),
            Some(OrderStageRestore::Unproven { quiet: 1, .. })
        )
    };
    assert!(quiet_one(&core), "{:?}", core.unproven_named(&order_client_id));
    assert_eq!(unproven_notes(&core), 1, "no second note");

    run_told(&mut core, Some(&[]), Vec::new());
    assert_eq!(unread_notes(&core, &order_client_id), 1, "its symbol unread: one note");
    assert!(
        quiet_one(&core),
        "still unproven, its count kept: {:?}",
        core.unproven_named(&order_client_id)
    );

    for _ in 1..RESTORE_QUIET_PASSES {
        assert!(heard(&events).is_empty(), "{:?}", heard(&events));
        run_told(&mut core, Some(&[ETH]), Vec::new());
    }
    let got = heard(&events);
    assert!(got.len() == 1 && got[0].0.contains(RESTORE_GONE), "{got:?}");
    assert!(core.cold.restored_orders.is_empty(), "gone");
}

/// **Admitted, and the client was told: the order is adopted** and a cancel of it reaches the venue.
#[test]
fn an_order_on_an_admitted_symbol_the_client_was_told_about_is_adopted_and_cancellable() {
    let dir = Scratch::reserved("vco-restore-told-adopt");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);

    run_told(&mut core, Some(&[ETH]), vec![eth_report(&order_client_id)]);

    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status
            .is_live(),
        "adopted live"
    );
    assert_eq!(heard(&events), vec![accepted_q()]);
    assert!(core.cold.restored_orders.is_empty());
    core.hot.engine.cancel_order(vike_order_sessions::test_support::key(order_client_id.as_str()));
    assert_eq!(
        core.hot.engine.client.cancels,
        vec![order_client_id],
        "the adopted order is cancellable"
    );
}

/// **Re-admitted and told, but no price feed** (IBKR on 2026-11-06, the boot's `no price feed for the re-admitted`
/// and the bridge's market-data cap behind it): the symbol's price is the door's to refuse an opening order over,
/// and nothing about a resting order needs one. So the pass adopts it, the sweeps read no price for it and count
/// nothing, and each registry-driven cancel (the operator's, a mass cancel, the panic button, the safe state) reaches
/// it. The cancels go out one after the other because the recording client answers none of them.
#[test]
fn an_order_on_a_told_symbol_with_no_price_is_adopted_and_every_door_cancels_it() {
    let dir = Scratch::reserved("vco-restore-told-unpriced");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);
    core.hot.engine.price_board = Default::default();

    run_told(&mut core, Some(&[ETH]), vec![eth_report(&order_client_id)]);

    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status
            .is_live(),
        "adopted with no price on the board"
    );
    assert!(alert_kinds(&core).is_empty(), "nothing is held: {:?}", alert_kinds(&core));
    assert_eq!(
        core.closes_in_flight(0, ETH, 1, None),
        0.0,
        "a sweep counts nothing it cannot price"
    );

    let doors = [
        OrderIntent::Cancel(vike_order_sessions::test_support::key(order_client_id.as_str())),
        OrderIntent::MassCancel { venue: None, symbol: None, account: None },
        OrderIntent::MarketExit { venue: None, account: None },
    ];
    for (asked, door) in doors.into_iter().enumerate() {
        core.dispatch(Ingest::Command(Command::Order(door)));
        assert_eq!(core.hot.engine.client.cancels.len(), asked + 1, "{:?}", core.hot.recent);
    }
    core.enter_safe_state("the test's fault".to_string());
    assert_eq!(core.hot.engine.client.cancels, vec![order_client_id; 4], "{:?}", core.hot.recent);
}

/// **Admitted, the client was told, and the venue does not list it: gone**, as for a mounted symbol.
#[test]
fn an_order_on_a_told_symbol_the_venue_does_not_list_is_gone() {
    let dir = Scratch::reserved("vco-restore-told-gone");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);

    for _ in 0..PASSES_TO_PROOF {
        run_told(&mut core, Some(&[ETH]), Vec::new());
    }

    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    let got = heard(&events);
    assert!(got.len() == 1 && got[0].0.contains(RESTORE_GONE), "{got:?}");
    assert!(!file_owns(core, &dir).contains(&order_client_id), "the file forgot it");
}

/// **THE FIX. Admitted, and the client was NOT told: the order is HELD, never retired.** The venue's
/// silence about a symbol the client did not read says nothing, so the mount hears nothing, the file
/// keeps the entry, nothing is counted gone, and one note names the order. A LATER pass whose client
/// has been told adopts it.
#[test]
fn an_order_on_an_admitted_symbol_the_client_was_not_told_about_is_held_and_adopted_once_told() {
    let dir = Scratch::reserved("vco-restore-untold-held");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);

    run_told(&mut core, Some(&[]), Vec::new());

    assert!(heard(&events).is_empty(), "no phantom Canceled: {:?}", heard(&events));
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 0);
    assert!(core.restored_has(&order_client_id), "still restored, still waiting");
    assert!(
        core.hot.engine.registry.is_empty(),
        "and not adopted from a report that cannot list it"
    );
    assert_eq!(unread_notes(&core, &order_client_id), 1, "recent: {:?}", core.hot.recent);

    run_told(&mut core, Some(&[ETH]), vec![eth_report(&order_client_id)]);

    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status
            .is_live(),
        "adopted once the client is told"
    );
    assert_eq!(heard(&events), vec![accepted_q()]);
    assert_eq!(
        file_owns(core, &dir),
        vec![order_client_id],
        "an adoption leaves the file as it was"
    );
}

/// The hold is said ONCE per order, not once per pass (a pass runs every interval for as long as the
/// client is not told).
#[test]
fn a_held_order_is_announced_once_not_every_pass() {
    let dir = Scratch::reserved("vco-restore-untold-once");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);

    for _ in 0..3 {
        run_told(&mut core, Some(&[]), Vec::new());
    }

    assert_eq!(unread_notes(&core, &order_client_id), 1, "recent: {:?}", core.hot.recent);
}

/// A held order's file entry survives the process: the next boot still knows whose it was.
#[test]
fn a_held_orders_file_entry_survives() {
    let dir = Scratch::reserved("vco-restore-untold-file");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);

    run_told(&mut core, Some(&[]), Vec::new());

    assert_eq!(file_owns(core, &dir), vec![order_client_id]);
}

/// **A pass that names no list judges the engine's scope, as it always did**: a client that keeps
/// none (every venue but the three that admit symbols) and every journal written before the field.
#[test]
fn a_pass_with_no_list_judges_the_engines_symbols_as_before() {
    let dir = Scratch::reserved("vco-restore-nolist");
    let (_order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);

    for _ in 0..PASSES_TO_PROOF {
        run_told(&mut core, None, Vec::new());
    }

    assert_eq!(
        core.cold.restore_counters.restored_orders_gone, 1,
        "the engine serves the symbol: judged"
    );
    assert_eq!(heard(&events).len(), 1);
}

/// The MOUNTED symbol is always read, whatever the list says: an empty list holds nothing there.
#[test]
fn the_mounted_symbol_is_judged_whatever_the_list_says() {
    let dir = Scratch::reserved("vco-restore-mounted");
    let (_order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    for _ in 0..PASSES_TO_PROOF {
        run_told(&mut core, Some(&[]), Vec::new());
    }

    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
}

/// A symbol DECLARED at assembly (a leg, not an admission) is the engine's scope as before, list or
/// no list: only an on-demand row depends on what the client was told.
#[test]
fn a_declared_extra_symbol_is_judged_whatever_the_list_says() {
    let dir = Scratch::reserved("vco-restore-declared");
    let (_order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    core.hot.engine.push_extra_symbol("DECLUSDT".into());
    core.cold.restored_orders.with(&mut core.rare, |o| {
        for (entry, _) in o.values_mut() {
            entry.symbol = Some("DECLUSDT".into());
        }
    });

    for _ in 0..PASSES_TO_PROOF {
        run_told(&mut core, Some(&[]), Vec::new());
    }

    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
}

/// **A symbol never admitted stays out**, even when a client claims it was told: the engine does not
/// serve it, so the pass cannot speak for it.
#[test]
fn a_symbol_the_engine_never_admitted_is_not_judged_even_if_a_client_lists_it() {
    let dir = Scratch::reserved("vco-restore-never-admitted");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    core.cold.restored_orders.with(&mut core.rare, |o| {
        for (entry, _) in o.values_mut() {
            entry.symbol = Some(ETH.into());
        }
    });

    for _ in 0..PASSES_TO_PROOF {
        run_told(&mut core, Some(&[ETH]), Vec::new());
    }

    assert_eq!(core.cold.restore_counters.restored_orders_gone, 0);
    assert!(core.restored_has(&order_client_id));
    assert!(
        core.unproven_named(&order_client_id).is_none(),
        "not this engine's symbol: not even held"
    );
    assert!(heard(&events).is_empty());
    assert_eq!(
        unread_notes(&core, &order_client_id),
        0,
        "nothing held: it is not this engine's symbol"
    );
}

/// The held divergence kinds of the two LOCAL-side sweeps (an order or a position the venue's report does
/// not mention), sorted.
fn orphan_kinds(core: &Core) -> Vec<ReconcileDivergenceKind> {
    let mut kinds: Vec<ReconcileDivergenceKind> = alert_kinds(core)
        .into_iter()
        .filter(|k| {
            matches!(
                k,
                ReconcileDivergenceKind::OrphanLocalOrder
                    | ReconcileDivergenceKind::OrphanLocalPosition
            )
        })
        .collect();
    kinds.sort();
    kinds
}

/// **The diff speaks only for the symbols the client READ** (decision 0216, the half the restore already
/// had). The engine holds a live order and a position in the admitted [`ETH`]; the pass's client was told
/// nothing and its report mentions neither (it never fetched the symbol): no `OrphanLocalOrder` and no
/// `OrphanLocalPosition` is held for what it could not have seen. Once a pass's client WAS told the
/// symbol, the same silence is the venue's answer and both rows are held, and a pass that names no list
/// sweeps as it always did.
#[test]
fn a_pass_holds_no_orphan_for_a_symbol_its_client_was_not_told_about() {
    let dir = Scratch::reserved("vco-diff-scope-unread");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);
    run_told(&mut core, Some(&[ETH]), vec![eth_report(&order_client_id)]);
    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status
            .is_live(),
        "premise: a live local order in ETH"
    );
    core.dispatch(Ingest::Event(Event::Fill(vike_model::events::FillEvent {
        trade_id: "t-eth".into(),
        order_client_id: key("c-eth"),
        venue: Venue::Sim,
        symbol: ETH.into(),
        side: 1,
        last_qty: 2.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Taker,
        timestamp: 1,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    })));
    assert!(
        core.hot.engine.account.positions.values().any(|p| p.size.abs() > 1.0),
        "premise: a local position in ETH"
    );
    // The venue's report carries a position row (so the position sweep is armed) for the mounted symbol only.
    let flat_btc = vike_model::PositionStatusReport::flat(vike_model::Venue::Sim, "BTCUSDT");
    let pass = |admitted: Option<Vec<String>>| ReconcileReports {
        admitted_symbols: admitted,
        positions: vec![flat_btc.clone()],
        ..pass_for("sim", None, Vec::new(), Vec::new())
    };

    core.reconcile_reports(pass(Some(Vec::new())));
    assert_eq!(orphan_kinds(&core), Vec::new(), "ETH was not read: {:?}", alert_kinds(&core));

    core.reconcile_reports(pass(Some(vec![ETH.to_string()])));
    core.reconcile_reports(pass(Some(vec![ETH.to_string()]))); // held on its second pass in a row
    assert_eq!(
        orphan_kinds(&core),
        vec![
            ReconcileDivergenceKind::OrphanLocalOrder,
            ReconcileDivergenceKind::OrphanLocalPosition
        ],
        "ETH was read and the venue said nothing: both are the venue's answer"
    );
}

/// A pass whose client keeps no list (`None`: every venue but the three that admit symbols) sweeps the
/// engine's symbols as it always did: the scope narrows nothing it was not asked to.
#[test]
fn a_pass_with_no_list_sweeps_an_admitted_symbol_as_before() {
    let dir = Scratch::reserved("vco-diff-scope-nolist");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_on_admitted_eth(&dir, &nb, &events);
    run_told(&mut core, Some(&[ETH]), vec![eth_report(&order_client_id)]);

    core.reconcile_reports(pass_for("sim", None, Vec::new(), Vec::new()));
    core.reconcile_reports(pass_for("sim", None, Vec::new(), Vec::new())); // held on its second pass

    assert_eq!(
        orphan_kinds(&core),
        vec![ReconcileDivergenceKind::OrphanLocalOrder],
        "{:?}",
        alert_kinds(&core)
    );
}
