//! The targets of a restored engine: the symbols it holds beyond its own.

use super::*;

#[test]
fn the_symbols_an_engine_holds_beyond_its_own_are_the_targets() {
    assert_eq!(targets(&[restored()]), vec![target("bybit", "ETHUSDT")]);
}

/// **The legs of a combo the journal restored are the extras no admission made** ([`combo_legs`]): `lower_combo`
/// pushes them onto `extra_symbols` with no grid row, and the boot tells the gatewayhub each one so its reconcile
/// client reads them from the first pass, with the LIVE combos of the journal's registry that name it (a resting combo
/// keeps its legs read; an ended one does not). The admitted symbol stays [`targets`]'s alone, and a stopped engine's
/// tombstone names none.
#[test]
fn the_restored_combo_legs_are_the_extras_no_admission_made() {
    let mut snap = restored();
    snap.extra_symbols.extend([
        vike_marketdata::Symbol::new("BTC-25DEC26"),
        vike_marketdata::Symbol::new("BTC-20JUL26"),
    ]);
    let combo = |order_client_id: &str, status: vike_model::OrderStatus| {
        let legs = ["BTC-25DEC26", "BTC-20JUL26"].map(|symbol| vike_model::OrderComboLeg {
            symbol: symbol.into(),
            ratio: 1,
            limit: None,
        });
        let mut order = vike_model::OrderRecord::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Bybit,
            combo_legs: legs.to_vec(),
            ..Default::default()
        });
        order.status = status;
        (vike_model::OrderClientId::new(order_client_id), order)
    };
    snap.registry.push(combo("resting", vike_model::OrderStatus::Accepted));
    snap.registry.push(combo("ended", vike_model::OrderStatus::Filled));
    let resting = vec!["resting".to_string()];
    assert_eq!(
        combo_legs(std::slice::from_ref(&snap)),
        vec![
            (target("bybit", "BTC-25DEC26"), resting.clone()),
            (target("bybit", "BTC-20JUL26"), resting)
        ]
    );
    assert_eq!(targets(std::slice::from_ref(&snap)), vec![target("bybit", "ETHUSDT")]);
    (snap.route_key, snap.stand_in) = (Some(vike_execution::testing::account_key("bybit")), true);
    assert!(combo_legs(&[snap]).is_empty(), "a tombstone runs no engine");
}

#[test]
fn a_labelled_engine_is_addressed_by_its_route_key() {
    let mut snap = restored();
    snap.route_key = Some(vike_execution::testing::account_key("bybit#ALT"));
    assert_eq!(targets(&[snap]), vec![target("bybit#ALT", "ETHUSDT")]);
}

#[test]
fn a_declared_leg_and_a_repeat_are_not_targets() {
    // A DECLARED leg is configuration the mount states again at boot: listed in `extra_symbols` with a
    // grid row that is NOT on-demand. (An ADMITTED symbol is listed there too, with an on-demand row —
    // `restored()` is that case, and it is a target.)
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Bybit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<vike_order_sessions::OrderSessions>::default(),
        Venue::Bybit,
        "BTCUSDT",
    );
    engine.push_extra_symbol("ETHUSDT".into());
    engine.gate.limits.symbol_rows.set_grid(
        vike_marketdata::Symbol::new("ETHUSDT"),
        vike_model::SymbolGrid { tick_size: Some(0.5), lot_size: Some(0.5), ..Default::default() },
    );
    engine.submit_order(&limit("leg", "ETHUSDT"), 1_000, &mut EventBusOutbox::default());
    let leg = engine.snapshot_state();
    assert!(!leg.registry.is_empty(), "the fixture holds an order on the leg");
    assert!(
        targets(&[leg]).is_empty(),
        "the mount states a declared leg again; nothing to refresh"
    );
    let again = targets(&[restored(), restored()]);
    assert_eq!(again, vec![target("bybit", "ETHUSDT")], "one admission per account and symbol");
}

/// A terminal order and a flat book hold nothing, yet the symbol an earlier run ADMITTED is still a
/// target: it is restored into the engine with no mark, and only the boot pass subscribes its price (it
/// was NOT a target before, and the CI box's restored flat ETHUSDT was denied `no-reference-price` for ever).
#[test]
fn an_admitted_symbol_is_a_target_though_the_engine_holds_nothing_in_it() {
    let mut snap = restored();
    for (_, order) in &mut snap.registry {
        order.status = vike_model::OrderStatus::Canceled;
    }
    snap.account.positions.clear();
    assert_eq!(targets(&[snap]), vec![ReadmitTarget { flat: true, ..target("bybit", "ETHUSDT") }]);
}

/// The engine's own symbol and a declared leg stay out even when the engine holds nothing: only an
/// admission (an on-demand row) is a target.
#[test]
fn a_flat_engine_with_no_admission_has_no_target() {
    let mut snap = restored();
    snap.registry.clear();
    snap.account.positions.clear();
    snap.extra_symbols.clear();
    snap.limits.symbol_rows.clear_grids();
    assert!(targets(&[snap]).is_empty());
}
