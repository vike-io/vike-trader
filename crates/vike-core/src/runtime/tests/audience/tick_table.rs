//! The tick table equals the rule: at assembly, after a runtime unmount or mount, and on a two-account core.

use super::*;
use vike_order_sessions::OrderSessions;

// ---- the tick table equals the rule ---------------------------------------------------------------

/// Every pair a mount of [`table_core`] (or a runtime mount added to it) is a tick candidate for,
/// plus pairs nobody hears: an unknown symbol, an unknown venue, and the foreign leg's own venue.
const TABLE_PROBES: &[(&str, &str)] = &[
    ("sim", "BTCUSDT"),
    ("sim", "ETHUSDT"),
    ("sim", "BTC-USDT-SWAP"),
    ("sim", "SOLUSDT"),
    ("sim", "XRPUSDT"),
    ("sim", "NOPE"),
    ("other", "BTCUSDT"),
    ("okx", "BTC-USDT-SWAP"),
    ("okx", "BTCUSDT"),
];

/// **The table equals the rule**: for every probe, the table's slots are exactly the slots
/// `mount_hears` answers `true` for on [`Audience::Tick`], in the same order; and every pair the
/// table holds at all, probed or not, passes the same check, so it holds nothing the rule rejects.
fn assert_table_is_the_rule(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    probes: &[(&str, &str)],
    when: &str,
) {
    for &(venue, symbol) in probes {
        assert_eq!(
            table(core, venue, symbol),
            hearers(core, venue, symbol, Audience::Tick),
            "{when}: the tick table disagrees with the rule on ({venue}, {symbol})"
        );
    }
    for (key, slots) in &core.cold.tick_audience {
        let (venue, symbol) = (key.venue, key.symbol.as_str());
        assert_eq!(
            slots.to_vec(),
            hearers(core, venue.word(), symbol, Audience::Tick),
            "{when}: the tick table's own entry ({venue}, {symbol}) disagrees with the rule"
        );
    }
}

/// At assembly: two mounts on one pair, a mount with declared (and repeated) legs, a plain mount on
/// the leg's symbol and a mount on another symbol.
#[test]
fn the_tick_table_is_the_rule_at_assembly() {
    let core = table_core();
    assert_table_is_the_rule(&core, TABLE_PROBES, "at assembly");
    // ...and the check is not vacuous here: the shapes above are in the table, each slot once
    assert_eq!(table(&core, "sim", "BTCUSDT"), [0, 1, LEGS]);
    assert_eq!(table(&core, "sim", "ETHUSDT"), [LEGS, 3]);
    assert_eq!(table(&core, "sim", "SOLUSDT"), [4]);
    assert!(row_of(&core, "sim", "NOPE").is_none());
    assert!(row_of(&core, "other", "BTCUSDT").is_none());
}

/// After a runtime UNMOUNT of the middle mount: its slot leaves every pair, the others keep theirs.
#[test]
fn the_tick_table_follows_a_runtime_unmount() {
    let mut core = table_core();
    core.unmount_strategy_runtime("legs", vike_model::UnmountPosition::Keep);
    assert!(core.hot.mounts[LEGS].is_none(), "the unmount left slot {LEGS} a tombstone");
    assert_table_is_the_rule(&core, TABLE_PROBES, "after unmounting slot 2");
    assert_eq!(table(&core, "sim", "BTCUSDT"), [0, 1]);
    assert_eq!(table(&core, "sim", "ETHUSDT"), [3]);
    assert!(row_of(&core, "sim", "BTC-USDT-SWAP").is_none());
}

/// After runtime MOUNTS behind a tombstone: one on a pair the table already holds, one on a pair it
/// did not; both land on fresh slots, appended in mount order.
#[test]
fn the_tick_table_follows_a_runtime_mount() {
    let mut core = table_core();
    core.unmount_strategy_runtime("legs", vike_model::UnmountPosition::Keep);
    core.mount_strategy_runtime(sim_spec("late-btc", "BTCUSDT"));
    core.mount_strategy_runtime(sim_spec("late-xrp", "XRPUSDT"));
    assert_eq!(core.hot.mounts.len(), 7, "two fresh slots appended: {:?}", core.hot.recent);
    assert!(
        core.hot.mounts[5].is_some() && core.hot.mounts[6].is_some(),
        "both runtime mounts are live"
    );
    assert_table_is_the_rule(&core, TABLE_PROBES, "after two runtime mounts");
    assert_eq!(table(&core, "sim", "BTCUSDT"), [0, 1, 5]);
    assert_eq!(table(&core, "sim", "XRPUSDT"), [6]);
}

/// One engine on `binance` whose ROUTING key is `route_key`: `mount_account_tests`' fixture shape
/// (canonical venue everywhere, `route_key` decorated).
fn binance_engine(route_key: &str) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTCUSDT",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.route_key = vike_execution::testing::account_key(route_key);
    e
}

/// A mount on `binance` at 1m naming `account`, under its own `controller_id`.
fn account_mount(
    controller_id: &str,
    account: AccountLabel,
    symbol: &str,
    symbols: Vec<MountLeg>,
) -> Mount {
    Mount {
        order_client_id_code: None,
        account: Some(account),
        symbols,
        controller_id: Some(controller_id.to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        interval: "1m".into(),
        strategy: Box::new(Mute).into(),
    }
}

/// Two accounts of one exchange: the table is keyed by the mount's VENUE, which both accounts share,
/// so both accounts' mounts on one symbol hear its ticks, and an account's route key is no venue.
#[test]
fn the_tick_table_is_the_rule_on_a_two_account_core() {
    let alt = AccountLabel::parse("ALT").expect("a legal label");
    let config = CoreConfig {
        seed_cash: 1_000.0,
        strategy: Some(account_mount("d-btc", AccountLabel::Default, "BTCUSDT", Vec::new())),
        extra_mounts: vec![
            account_mount("alt-btc", alt, "BTCUSDT", Vec::new()),
            account_mount("alt-sol", alt, "SOLUSDT", vec![MountLeg::same_venue("BTCUSDT")]),
        ],
        ..CoreConfig::default()
    };
    let mut core =
        core_of(binance_engine("binance"), vec![(1_000.0, binance_engine("binance#ALT"))], config);
    let probes: &[(&str, &str)] = &[
        ("binance", "BTCUSDT"),
        ("binance", "SOLUSDT"),
        ("binance", "NOPE"),
        ("binance#ALT", "BTCUSDT"),
        ("sim", "BTCUSDT"),
    ];
    assert_table_is_the_rule(&core, probes, "two accounts");
    assert_eq!(table(&core, "binance", "BTCUSDT"), [0, 1, 2]);
    assert_eq!(table(&core, "binance", "SOLUSDT"), [2]);
    assert!(row_of(&core, "binance#ALT", "BTCUSDT").is_none());

    core.unmount_strategy_runtime("alt-btc", vike_model::UnmountPosition::Keep);
    assert_table_is_the_rule(&core, probes, "two accounts, slot 1 unmounted");
    assert_eq!(table(&core, "binance", "BTCUSDT"), [0, 2]);
}
