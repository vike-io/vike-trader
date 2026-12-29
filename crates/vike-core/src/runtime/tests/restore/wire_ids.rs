//! The wire-id translation (decision 0121): reports that name an order by its wire id.

use super::*;

// --- the wire-id translation (decision 0121): a venue whose reports name an order by a function of
// --- its order client id (Hyperliquid's keccak cloid), not by the order client id.

/// The wire id the fake client of the tests below derives for `order_client_id`.
const WIRE: &str = "0xw-";

fn wire_of(order_client_id: impl AsRef<str>) -> OrderClientId {
    format!("{WIRE}{}", order_client_id.as_ref()).into()
}

/// Boot 2 whose client translates: its reports name the restored `order_client_id` by `wire_of(order client id)`.
fn restart_wire(
    dir: &Scratch,
    nb: &NextQuote,
    events: &Events,
    order_client_id: &OrderClientId,
) -> Core {
    use vike_order_sessions::test_support::key;
    let mut core = restart(dir, nb, events);
    core.hot.engine.client.wire_ids =
        vec![(key(order_client_id.as_str()), key(wire_of(order_client_id).as_str()))];
    core
}

/// A venue open-order row that carries ONLY the wire id, on the venue's own spelling of the symbol
/// (`@107`, a spot coin) rather than the unified one the ownership file remembers.
fn wire_report(order_client_id: &OrderClientId, status: OrderStatus) -> OrderStatusReport {
    OrderStatusReport {
        order_client_id: Some(vike_order_sessions::test_support::key(
            wire_of(order_client_id).as_str(),
        )),
        symbol: "@107".into(),
        ..report(order_client_id, status)
    }
}

/// 19 — **A report that carries only the wire id is matched to the restored order client id and ADOPTED**:
/// the registry holds the order under the REAL order client id and the UNIFIED symbol (the spot coin of the
/// report is remapped from the ownership record), the mount hears the `Accepted` with its id, the client
/// is told `(order client id, symbol)`, and the diff that follows raises no `UnknownOrder` (the wire spelling
/// is nowhere in the registry). An external order beside it keeps its own id and symbol untouched.
#[test]
fn a_report_carrying_only_the_wire_id_is_adopted_under_the_real_order_client_id() {
    let dir = Scratch::reserved("vco-restore-wire-adopt");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_wire(&dir, &nb, &events, &order_client_id);

    let external = OrderStatusReport {
        order_client_id: Some(vike_order_sessions::test_support::key(
            wire_of("someone-elses").as_str(),
        )),
        symbol: "@999".into(),
        ..report(&oid("x"), OrderStatus::Accepted)
    };
    run_held(
        &mut core,
        vec![wire_report(&order_client_id, OrderStatus::Accepted), external],
        Vec::new(),
    );

    let adopted = core
        .hot
        .engine
        .registry
        .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
        .expect("adopted under the real order client id");
    assert!(adopted.status.is_live());
    assert_eq!(
        adopted.request.symbol, "BTCUSDT",
        "the spot coin is remapped to the unified symbol"
    );
    assert!(
        !core.hot.engine.registry.contains_key(&vike_order_sessions::test_support::key(
            wire_of(&order_client_id).as_str()
        )),
        "the wire spelling never enters the registry"
    );
    assert!(
        !core.hot.engine.registry.contains_key(&vike_order_sessions::test_support::key(
            wire_of("someone-elses").as_str()
        )),
        "an order the file does not know is untouched"
    );
    assert_eq!(
        heard(&events),
        vec![accepted_q()],
        "the mount's liveness confirmation, with its id"
    );
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
    assert_eq!(
        core.hot.engine.client.adopted,
        vec![vike_execution::RestoredOrder {
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            ..vike_execution::RestoredOrder::new(
                vike_order_sessions::test_support::key(order_client_id.as_str()),
                "BTCUSDT"
            )
        }],
        "the client is told the adopted (order client id, unified symbol, the report's venue order id)"
    );
    let kinds = alert_kinds(&core);
    assert_eq!(
        kinds,
        vec![ReconcileDivergenceKind::UnknownOrder],
        "only the external one: {kinds:?}"
    );
    assert!(core.cold.restored_orders.is_empty());
}

/// 20 — **Absent with a translating client is still GONE**: the wire map changes how a report is
/// READ, not what silence means.
#[test]
fn an_absent_wire_id_is_gone() {
    let dir = Scratch::reserved("vco-restore-wire-gone");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_wire(&dir, &nb, &events, &order_client_id);

    run_silence_until_gone(&mut core);

    let got = heard(&events);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.contains(RESTORE_GONE), "{got:?}");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    assert!(core.hot.engine.client.adopted.is_empty(), "nothing adopted, nothing announced");
}

/// 21 — **A fill that carries the wire id is a fill of the real order client id**: the restore counts the order
/// filled while down, and the existing `MissingFill` path books the fill under the REAL order client id (the
/// held alert's proposed fill names it), so `mount_for_order` can find the mount.
#[test]
fn a_fill_carrying_the_wire_id_becomes_a_fill_of_the_real_order_client_id() {
    let dir = Scratch::reserved("vco-restore-wire-fill");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_wire(&dir, &nb, &events, &order_client_id);
    let wire_fill = FillReport {
        order_client_id: Some(vike_order_sessions::test_support::key(
            wire_of(&order_client_id).as_str(),
        )),
        symbol: "@107".into(),
        ..fill_of(&order_client_id)
    };

    run(&mut core, Vec::new(), vec![wire_fill]);

    assert_eq!(
        core.cold.restore_counters.restored_orders_filled_while_down, 1,
        "filled while down"
    );
    assert_eq!(
        core.cold.restore_counters.restored_orders_gone, 0,
        "never gone: the fill is the evidence"
    );
    let missing = core
        .cold
        .reconcile_alerts
        .values()
        .find(|a| a.kind == ReconcileDivergenceKind::MissingFill)
        .expect("the existing path holds the fill");
    let names: Vec<String> = missing
        .proposed_events
        .iter()
        .filter_map(|e| match e {
            Event::Fill(f) => {
                Some(vike_order_sessions::test_support::name(f.order_client_id).to_string())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        names,
        vec![order_client_id.as_str()],
        "the proposed fill names the real order client id, not the wire id"
    );
}

/// 22 — **A client with the default `wire_id_for` (`None`) behaves exactly as today**: a report that
/// merely LOOKS wire-shaped is an external order, the restored order client id it never named is gone, and no
/// symbol is rewritten.
#[test]
fn a_client_without_a_wire_id_reads_the_reports_as_it_always_did() {
    let dir = Scratch::reserved("vco-restore-wire-default");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    assert!(core.hot.engine.client.wire_ids.is_empty(), "precondition: the default client");

    run_held(&mut core, vec![wire_report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert!(core.hot.engine.registry.is_empty(), "nothing is translated, so nothing is adopted");
    assert_eq!(
        core.cold.restore_counters.restored_orders_gone, 0,
        "the real order client id is absent: unproven, held"
    );
    assert!(core.unproven_named(&order_client_id).is_some(), "and noted as such");
    assert_eq!(alert_kinds(&core), vec![ReconcileDivergenceKind::UnknownOrder]);
    assert!(core.hot.engine.client.adopted.is_empty());
}

/// 23 — **Every adoption is announced to the client, with or without a wire id**, once: a second
/// pass over the same reports announces nothing (the order is already in the registry).
#[test]
fn the_adopted_pairs_reach_the_client_once() {
    let dir = Scratch::reserved("vco-restore-adopt-announce");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    assert_eq!(
        core.hot.engine.client.adopted,
        vec![vike_execution::RestoredOrder {
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            ..vike_execution::RestoredOrder::new(
                vike_order_sessions::test_support::key(order_client_id.as_str()),
                "BTCUSDT"
            )
        }],
        "the report's venue order id rides with the pair"
    );
    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert_eq!(core.hot.engine.client.adopted.len(), 1, "a repeat pass announces nothing");
}

/// 24 — **A FILLED report under the wire id is filled while down**: the terminal row is rewritten
/// too, so the verdict names the real order client id; it is neither adopted nor announced to the client.
#[test]
fn a_filled_report_under_the_wire_id_is_filled_while_down() {
    let dir = Scratch::reserved("vco-restore-wire-filled-status");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_wire(&dir, &nb, &events, &order_client_id);

    run(&mut core, vec![wire_report(&order_client_id, OrderStatus::Filled)], Vec::new());

    assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1);
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 0);
    assert!(core.hot.engine.registry.is_empty(), "a filled order is not adopted");
    assert!(core.hot.engine.client.adopted.is_empty());
}

/// 25 — **A pass that translates parses no wire id in the core** (decision 0317's amendment of 2026-12-28, the compile
/// fence's P3): the client answers the wire id's KEY in the core's table, so the translation step reads keys only and
/// the order is adopted all the same. Debug builds count the parses a thread makes
/// (`vike_order_sessions::parses_on_this_thread`), and the core here runs on the test thread.
#[cfg(debug_assertions)]
#[test]
fn a_pass_that_translates_parses_no_wire_id_in_the_core() {
    let dir = Scratch::reserved("vco-restore-wire-no-parse");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_wire(&dir, &nb, &events, &order_client_id);
    let rows = vec![wire_report(&order_client_id, OrderStatus::Accepted)];

    let before = vike_order_sessions::parses_on_this_thread();
    run(&mut core, rows, Vec::new());

    assert_eq!(
        vike_order_sessions::parses_on_this_thread(),
        before,
        "the pass keyed the venue's wire id itself"
    );
    assert!(
        core.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str())),
        "and adopted the order under its own key"
    );
}
