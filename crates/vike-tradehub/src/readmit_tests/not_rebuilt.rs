//! a restored engine the boot did not rebuild, holding something (review r2, finding 5)

use super::*;

/// **A journaled engine that holds a resting order or a position but is not among the engines this boot
/// built is said at ERROR and listed NOT RUNNING with what it holds**, so the position is not left at the venue
/// with nothing watching it and only a WARN in the core's log. An engine that runs, a flat one and a stopped
/// engine's tombstone are not flagged; an account the boot listed already keeps its reason and gains what it
/// holds.
#[test]
fn a_restored_engine_that_holds_something_and_was_not_rebuilt_is_listed_with_what_it_holds() {
    let mut twin = restored();
    let account = vike_execution::testing::account_key;
    (twin.venue, twin.route_key) = (Venue::Binance, Some(account("binance#PERP")));
    let mut tombstone = restored();
    (tombstone.route_key, tombstone.stand_in) = (Some(account("bybit")), true);
    let flat = Engine::new(
        Account::new(1.0, Venue::Okx, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<vike_order_sessions::OrderSessions>::default(),
        Venue::Okx,
        "BTC-USDT-SWAP",
    )
    .snapshot_state();
    let holds = restored_exposure(&[twin, tombstone, flat, restored()]);
    let keys: Vec<String> = holds.iter().map(|h| h.route_key.word()).collect();
    assert_eq!(
        keys,
        ["binance#PERP", "bybit"],
        "the flat engine and the tombstone hold nothing to flag"
    );
    assert!(holds[0].live_orders > 0, "the fixture's orders are resting");

    // Both run: nothing to say.
    let mut listed = Vec::new();
    let running = vec![
        vike_execution::testing::account_key("binance#PERP"),
        vike_execution::testing::account_key("bybit"),
    ];
    assert!(flag_unmanaged_exposure(&holds, &running, &mut listed).is_empty() && listed.is_empty());

    // The twin was not rebuilt: flagged, listed with its orders. `bybit` runs and is left alone.
    let running = vec![vike_execution::testing::account_key("bybit")];
    let flagged = flag_unmanaged_exposure(&holds, &running, &mut listed);
    assert_eq!(flagged, [vike_execution::testing::account_key("binance#PERP")]);
    let entry = &listed[0];
    assert_eq!((entry.account.venue(), entry.route_key().as_str()), ("binance", "binance#PERP"));
    assert_eq!(entry.account.label_text(), Some("PERP"));
    assert!(
        entry.reason.contains("NOT managed") && entry.reason.contains("order(s) resting"),
        "{}",
        entry.reason
    );

    // An account the boot listed already keeps its reason and gains what it holds.
    let mut listed = vec![vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of(
            "binance",
            AccountLabel::parse("PERP").expect("a label"),
        ),
        tier: None,
        reason: "account inactive".into(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }];
    flag_unmanaged_exposure(&holds, &running, &mut listed);
    assert_eq!(listed.len(), 1);
    assert!(listed[0].reason.starts_with("account inactive; restored state is NOT managed"));
}
