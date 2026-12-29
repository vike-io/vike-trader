//! The lane twin at LIVE (the owner opened the tier for it, 2026-10-19).

use super::*;

/// **`follow_lane_twins` for LIVE**: the demo rules hold unchanged for a mainnet twin, and the words name
/// the tier it runs at. A flat twin whose figure is cleared is stopped and listed with the LIVE sentence
/// (never sent to the demo account); one that holds a position or an order stays UP, as `live`, with
/// nothing cancelled and nothing listed; it is released when the row returns, and the door's refusal
/// for it says the perp lane is not running.
#[test]
fn a_live_lane_twin_is_followed_like_a_demo_one_and_says_live() {
    use vike_tradehub_client::wire::{CommandWire, OrderRequestWire};
    // Flat, figure cleared: stopped, and told what to do on the LIVE account.
    let (world, mut watcher) = node_running_a_live_lane_twin();
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
        Some(&Some(Live)),
        "known as a live engine"
    );
    assert!(
        watcher.twins.contains(&vike_execution::testing::account_key("binance#PERP")),
        "known as a derived twin"
    );
    world.directory(parent_at(Live, true, None));
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#PERP".to_string()], "the twin, and only the twin");
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].reason,
        "the perp lane is not running: state a leverage on the binance live account to start it"
    );
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance")),
        "the spot engine keeps running"
    );
    let order = CommandWire::Submit(OrderRequestWire {
        order_client_id: "c-1".to_string(),
        venue: "binance".to_string(),
        symbol: "BTCUSDT.P".to_string(),
        side: 1,
        qty: 0.01,
        order_type: "market".to_string(),
        price: None,
        trigger_price: None,
        reduce_only: false,
        account: Some("PERP".to_string()),
        time_in_force: None,
        gtd_expiry: None,
        display_quantity: None,
        release: None,
        trail: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
    });
    let said = crate::server::refusal::not_running_refusal(&order, &listed).expect("refused").text;
    assert!(said.contains("on the binance live account"), "{said}");
    assert!(!said.contains("demo account"), "never sent to the demo account: {said}");

    // Holding a position or a resting order: kept up as LIVE, nothing stopped, nothing listed.
    for holding in ["position", "resting stop-loss"] {
        let (world, mut watcher) = node_running_a_live_lane_twin();
        if holding == "position" {
            world.holds("binance#PERP", "BTCUSDT.P", 0.5);
        } else {
            world.rests("binance#PERP");
        }
        world.directory(parent_at(Live, true, None));
        world.change();
        watcher.tick();
        assert!(world.stops().is_empty(), "{holding}: nothing is stopped");
        assert_eq!(world.publications(), 0, "{holding}: nothing is listed NOT RUNNING");
        assert_eq!(
            watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
            Some(&Some(Live)),
            "{holding}: kept up AS LIVE, never reported as demo"
        );
        assert!(
            watcher.held_twins.contains_key(&vike_execution::testing::account_key("binance#PERP")),
            "{holding}: said and tracked"
        );
        assert!(world.started().is_empty());

        // The figure is stated again: released, and being flat afterwards stops nothing.
        world.directory(parent_at(Live, true, Some(8.0)));
        world.change();
        watcher.tick();
        assert!(watcher.held_twins.is_empty(), "{holding}: no longer a vanished twin");
        world.flat("binance#PERP");
        watcher.tick();
        assert!(world.stops().is_empty(), "{holding}: its row is back: flat or not, it runs");
    }
}

/// **Two active tiers on the default account (the owner activates the demo row beside the live one) derive no
/// twin of either**: the account does not run, and a flat live twin that was running is stopped with the
/// sentence that is true (two active tiers: deactivate one), never "state a leverage" about a row that
/// states one. The spot engine keeps running (an absent or conflicting answer is not a statement the watcher
/// stops an account on); a twin holding a position stays up as `live`, as when the figure is cleared.
#[test]
fn two_active_tiers_stop_a_flat_live_twin_in_words_and_keep_up_a_holding_one() {
    let both_active = || {
        parent_rows(vec![
            default_row(3, Demo, true, Some(5.0)),
            default_row(4, Live, true, Some(2.0)),
        ])
    };
    let (world, mut watcher) = node_running_a_live_lane_twin();
    world.directory(both_active());
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#PERP".to_string()], "the twin only");
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].reason,
        "the perp lane is not running: the binance default account has two active tiers (a demo \
         row and a live row): deactivate the one you do not mean"
    );
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance")),
        "the spot engine is not stopped on a conflict"
    );

    let (world, mut watcher) = node_running_a_live_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(both_active());
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty(), "a holding twin is kept up");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
        Some(&Some(Live))
    );
    assert!(watcher.held_twins.contains_key(&vike_execution::testing::account_key("binance#PERP")));
}

/// **What the watcher WANTS of a live default row**: with no leverage stated, exactly the default account and
/// no twin (the opening of `live` changes nothing for it); with one stated, the twin as a DERIVED engine at
/// `live`; a `paper` row that states one grows none. Nothing here ever states a figure.
#[test]
fn a_live_default_row_wants_a_twin_only_when_it_states_a_leverage() {
    let route =
        |dir: &AccountDirectory| -> Vec<(String, Result<vike_model::AccountTier, ArmingBlock>)> {
            wanted_accounts(dir)
                .into_iter()
                .filter(|w| w.venue == "binance" && w.tier != Err(ArmingBlock::NoAccountRow))
                .map(|w| (w.route_key.word(), w.tier))
                .collect()
        };
    assert_eq!(route(&parent_at(Live, true, None)), [("binance".to_string(), Ok(Live))]);
    assert_eq!(
        route(&parent_at(Live, true, Some(5.0))),
        [("binance".to_string(), Ok(Live)), ("binance#PERP".to_string(), Ok(Live))]
    );
    let wanted = wanted_accounts(&parent_at(Live, true, Some(5.0)));
    let twin = wanted
        .iter()
        .find(|w| w.route_key == vike_execution::testing::account_key("binance#PERP"))
        .expect("derived");
    assert_eq!(twin.twin, AccountFollowTwin::Derived);
    assert_eq!(route(&parent_at(Paper, true, Some(5.0))), [("binance".to_string(), Ok(Paper))]);
}

/// **A live twin starts only when the live switch is on, and stops with its account's switch.** A derived
/// twin appearing beside a running live default account is started like any live account:
/// `flags.tradehub_live` off holds it NOT RUNNING with that reason (no start is attempted); on, it starts and
/// is known as a derived twin running at `live`. Switching the parent off (`account.active = 0`) stops BOTH
/// engines; nothing here ever states a leverage.
#[test]
fn a_live_twin_is_started_by_the_live_switch_and_stopped_by_the_accounts_switch() {
    // The leverage is stated while only the spot engine runs; the live switch is OFF.
    let world = Scripted::default();
    world.directory(parent_at(Live, true, None));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        Vec::new(),
    )
    .with_live_switch(false);
    world.directory(parent_at(Live, true, Some(5.0)));
    world.change();
    watcher.tick();
    assert!(world.started().is_empty(), "no start is attempted while the live switch is off");
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].route_key().as_str(), listed[0].tier, listed[0].reason.as_str()),
        ("binance#PERP", Some(Live), ArmingBlock::LiveSwitchOff.as_str())
    );

    // The switch is on: the twin starts, as a live engine and as a derived twin.
    let world = Scripted::default();
    world.directory(parent_at(Live, true, None));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        Vec::new(),
    );
    world.directory(parent_at(Live, true, Some(5.0)));
    world.change();
    world.next_start(started("binance#PERP", Live));
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#PERP".to_string()], "only the twin is started");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
        Some(&Some(Live))
    );
    assert!(watcher.twins.contains(&vike_execution::testing::account_key("binance#PERP")));

    // The account's switch: both engines go, and the twin is NOT the "state a leverage" sentence (the
    // figure is still stated; the account is off).
    world.directory(parent_at(Live, false, Some(5.0)));
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance".to_string(), "binance#PERP".to_string()]);
    let listed = world.last_published().expect("published");
    assert!(
        listed.iter().all(|nr| nr.reason == ArmingBlock::AccountInactive.as_str()),
        "{listed:?}"
    );
}

/// **A demo twin and a live twin are told apart by the tier the rows state, and one never answers for the
/// other.** The owner switches the account from demo to live in one commit (demo row off, live row on, both
/// stating a figure): the demo twin's engine is STOPPED and a LIVE one is started under the same route key;
/// nothing runs at the old tier, and the running record says `live`.
#[test]
fn switching_the_account_from_demo_to_live_replaces_the_twin_and_never_reuses_it() {
    let demo_row = |active: bool, leverage| vike_secrets::AccountRow {
        id: 3,
        venue: "binance".to_string(),
        tier: Demo,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active,
        last_verified_at: None,
        max_exposure: None,
        leverage: vike_secrets::AccountLeverage::new(leverage),
        symbol: Some("BTCUSDT".to_string()),
        margin_mode: None,
        facts: [("lane_twin_symbol".to_string(), "BTCUSDT.P".to_string())].into(),
    };
    let live_row = |active: bool| vike_secrets::AccountRow {
        id: 4,
        tier: Live,
        leverage: vike_secrets::AccountLeverage::new(2.0),
        ..demo_row(active, 5.0)
    };
    let world = Scripted::default();
    world.directory(parent_rows(vec![demo_row(true, 5.0), live_row(false)]));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#PERP"),
        ],
        Vec::new(),
    );
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
        Some(&Some(Demo))
    );

    // One commit: the demo row off, the live row on.
    world.directory(parent_rows(vec![demo_row(false, 5.0), live_row(true)]));
    world.change();
    world.next_start(started("binance", Live));
    world.next_start(started("binance#PERP", Live));
    watcher.tick();
    assert_eq!(
        world.stops(),
        vec!["binance".to_string(), "binance#PERP".to_string()],
        "both demo engines are stopped"
    );
    assert_eq!(world.started().len(), 2, "…and both are started again at the tier the row states");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
        Some(&Some(Live)),
        "the twin runs at LIVE"
    );
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance")),
        Some(&Some(Live))
    );
    // The first listing holds the default account alone; the second, both, each "restarting at live".
    let both = world.publication(1);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both.iter().all(|nr| nr.reason == "tier changed, restarting at `live`"), "{both:?}");
    assert_eq!(world.last_published(), Some(Vec::new()), "both are started and delisted");
}
