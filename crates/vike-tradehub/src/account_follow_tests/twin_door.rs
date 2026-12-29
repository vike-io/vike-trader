//! v0.1.80 review b: what the control door is told about the lane twins.

use super::*;

/// **The door is told a twin kept up only to be closed is closing-only, for as long as it is kept.** It is told
/// when the answer CHANGES (not at every poll), and the poll the twin is flat and stops the list is empty again.
#[test]
fn the_door_is_told_a_kept_up_lane_twin_is_closing_only_until_it_stops() {
    let (world, mut watcher) = node_running_a_lane_twin();
    assert_eq!(
        world.last_twin_flags(),
        (Vec::new(), Vec::new()),
        "a DERIVED twin is nobody's real account, and nothing is closing"
    );
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    assert_eq!(world.last_twin_flags(), (Vec::new(), vec!["binance#PERP".to_string()]));

    let told = world.twin_flag_publications();
    watcher.tick();
    watcher.tick();
    assert_eq!(world.twin_flag_publications(), told, "told when it changes, not at every poll");

    world.flat("binance#PERP");
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#PERP".to_string()]);
    assert_eq!(world.last_twin_flags(), (Vec::new(), Vec::new()), "stopped: nothing is closing");
}

/// **An operator's own account under the twin's label is told to the door as REAL** from the watcher's
/// construction on, so a boot that runs one never has the default account's perpetual orders rewritten onto it.
/// The derived twin is not told that way, and the answer follows the rows.
#[test]
fn the_door_is_told_an_operators_own_account_under_the_twins_label_is_real() {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &perp(), Demo),
    );
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#PERP"),
        ],
        Vec::new(),
    );
    assert_eq!(world.last_twin_flags(), (vec!["binance#PERP".to_string()], Vec::new()));

    // The real row goes: the label is free, and the door is told so at the next poll.
    world.rows(&AdapterPolicy::default().with_account("binance", &AccountLabel::Default, Demo));
    world.change();
    watcher.tick();
    assert_eq!(world.last_twin_flags(), (Vec::new(), Vec::new()));
}

/// **"Unknown" is not "flat".** A lane twin is kept up while it holds something, and the snapshot is what says
/// so; a node with no snapshot to read (no observe address) answers that it holds something, so the twin is not
/// stopped on an answer nobody could give. With a snapshot it is the published blocks and orders.
#[test]
fn nothing_to_read_is_not_flat() {
    assert!(
        holds_something(None, vike_execution::testing::account_key("binance#PERP")),
        "no publisher: kept up"
    );

    let mut snap = vike_execution::CoreSnapshot::empty(
        "binance",
        "BTCUSDT",
        vike_order_sessions::test_support::table(),
    );
    let flat = vike_execution::VenueBlock {
        venue: vike_model::Venue::Binance,
        route_key: vike_execution::testing::account_key("binance#PERP"),
        ..Default::default()
    };
    snap.portfolio.venues = vec![flat.clone()];
    let cell = Arc::new(arc_swap::ArcSwap::from_pointee(snap.clone()));
    let publisher = crate::publish::spawn(Arc::clone(&cell), None);
    assert!(
        !holds_something(Some(&publisher), vike_execution::testing::account_key("binance#PERP")),
        "a snapshot that says flat"
    );

    let held = vike_execution::PositionView {
        venue: "binance".into(),
        symbol: "BTCUSDT.P".into(),
        position_side: vike_model::events::PositionSide::Both,
        size: 0.5,
        average_price: 100.0,
        unrealized: 0.0,
        mark_source: None,
        leverage: 1.0,
        liquidation_price: 0.0,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        shares: Vec::new(),
        lot: None,
    };
    snap.portfolio.venues = vec![vike_execution::VenueBlock { positions: vec![held], ..flat }];
    cell.store(Arc::new(snap));
    assert!(
        holds_something(Some(&publisher), vike_execution::testing::account_key("binance#PERP")),
        "a published position"
    );
    publisher.shutdown();
}

/// **Deactivating the PARENT stops a lane twin that holds a position, like any deactivated account** (decision
/// 0169: `account.active` is the only switch, the stop does not close a position and says so at ERROR). The
/// keep-up rule is for a VANISHED row (the operator un-stated the leverage and asked for nothing else); a
/// deactivated parent leaves the twin's row present with `active = 0`, and that is a stop. This pins the
/// behaviour the v0.1.80 review reported (finding 3): both engines go, the twin is listed with the open position
/// in its reason, and nothing is kept up. Docs for 0184 item 5 must say so.
#[test]
fn deactivating_the_parent_stops_a_lane_twin_that_holds_a_position_like_any_account() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    let parent = vike_secrets::AccountRow {
        id: 3,
        venue: "binance".to_string(),
        tier: Demo,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active: false,
        last_verified_at: None,
        max_exposure: None,
        leverage: vike_secrets::AccountLeverage::new(5.0),
        symbol: Some("BTCUSDT".to_string()),
        margin_mode: None,
        facts: [("lane_twin_symbol".to_string(), "BTCUSDT.P".to_string())].into(),
    };
    world.directory(AccountDirectory::read(
        Ok::<_, String>(vike_secrets::AccountRows::Known(vec![parent])),
        Ok::<_, String>(None),
        Ok::<_, String>(vike_secrets::account_credentials::CredentialRegistry::new()),
    ));
    world.change();
    watcher.tick();

    let mut stops = world.stops();
    stops.sort();
    assert_eq!(stops, vec!["binance".to_string(), "binance#PERP".to_string()]);
    let listed = world.last_published().expect("published");
    let twin = listed.iter().find(|n| n.route_key() == "binance#PERP").expect("the twin is listed");
    assert!(
        twin.reason.contains("position open at venue: BTCUSDT.P 0.5"),
        "the stop says what it leaves: {:?}",
        twin.reason
    );
    assert_eq!(
        twin.block,
        Some(ArmingBlock::AccountInactive),
        "an inactive account, not a vanished lane: {:?}",
        twin.reason
    );
    assert!(
        watcher.held_twins.is_empty()
            && !watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP"))
    );
}

// ── the positive evidence a LIVE engine needs before the door treats it as the twin (review r2, finding 7) ──

/// A real account an operator labelled `PERP` at `tier` (a legacy "second account row" workaround, made
/// before the label was reserved).
fn real_perp_row(id: i64, tier: vike_model::AccountTier) -> vike_secrets::AccountRow {
    vike_secrets::AccountRow {
        label: Some("PERP".to_string()),
        ..default_row(id, tier, true, None)
    }
}

/// **The door is told which RUNNING engines are lane twins the rows DERIVED, and never an operator's own
/// `PERP` account.** At `live` the door treats an engine as the twin only on this word, because the published
/// block of a real live `PERP` account mounted on the perpetual symbol is the twin's to the letter. The set
/// follows the watcher's memory: told at the boot, kept while a twin holds something after its figure is
/// cleared, dropped when it stops, told again when it starts.
#[test]
fn the_door_is_told_the_derived_twins_that_run_and_never_a_real_live_perp_account() {
    let (world, mut watcher) = node_running_a_live_lane_twin();
    assert_eq!(world.last_derived_twins(), vec!["binance#PERP".to_string()], "told at the boot");

    // The figure is cleared while the twin holds a position: it stays up, and it is still the derived one.
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(parent_at(Live, true, None));
    world.change();
    watcher.tick();
    assert_eq!(
        world.last_derived_twins(),
        vec!["binance#PERP".to_string()],
        "kept up, still derived"
    );

    // Flat: stopped, and no longer told.
    world.flat("binance#PERP");
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#PERP".to_string()]);
    assert!(world.last_derived_twins().is_empty(), "a stopped twin is not the door's twin");

    // The figure is stated again: started, and told.
    world.directory(parent_at(Live, true, Some(5.0)));
    world.change();
    world.next_start(started("binance#PERP", Live));
    watcher.tick();
    assert_eq!(world.last_derived_twins(), vec!["binance#PERP".to_string()]);
    let told = world.derived_twin_publications();
    watcher.tick();
    watcher.tick();
    assert_eq!(world.derived_twin_publications(), told, "told when it changes, not at every poll");

    // A legacy REAL live PERP account derives no twin: it is reported as real and never as derived.
    let world = Scripted::default();
    world.directory(parent_rows(vec![
        default_row(3, Live, true, Some(5.0)),
        real_perp_row(4, Live),
    ]));
    let _watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#PERP"),
        ],
        Vec::new(),
    );
    assert!(world.last_derived_twins().is_empty(), "{:?}", world.last_derived_twins());
    assert_eq!(world.last_twin_flags().0, vec!["binance#PERP".to_string()], "…and told as real");
}

/// **A tier flip of a lane twin that HOLDS something waits until it is flat** (review r2, finding 5). The
/// restart would stop the engine and start a new one under the same route key that does not know the old one's
/// position or resting stop, and clear the NOT RUNNING entry that named them. So the twin stays UP at the tier it
/// runs at (closing-only for the door, ERROR repeated), nothing of it is stopped or started, the parent's own
/// restart is not held up, and the poll the twin is flat it is stopped and started at the tier the row states.
#[test]
fn a_tier_flip_of_a_lane_twin_that_holds_something_waits_until_it_is_flat() {
    for holding in ["position", "resting order"] {
        let (world, mut watcher) = node_running_a_live_lane_twin();
        if holding == "position" {
            world.holds("binance#PERP", "BTCUSDT.P", 0.5);
        } else {
            world.rests("binance#PERP");
        }
        world.directory(parent_at(Demo, true, Some(5.0)));
        world.change();
        world.next_start(started("binance", Demo));
        watcher.tick();

        assert_eq!(
            world.stops(),
            vec!["binance".to_string()],
            "{holding}: only the parent restarts"
        );
        assert_eq!(
            world.started(),
            vec!["binance".to_string()],
            "{holding}: the twin is not started again"
        );
        assert_eq!(
            watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
            Some(&Some(Live)),
            "{holding}: kept up at the tier it runs at"
        );
        assert!(
            watcher
                .restart_held
                .contains_key(&vike_execution::testing::account_key("binance#PERP")),
            "{holding}"
        );
        assert_eq!(
            world.last_twin_flags().1,
            vec!["binance#PERP".to_string()],
            "{holding}: the door is told it is closing-only"
        );
        assert_eq!(world.last_derived_twins(), vec!["binance#PERP".to_string()]);

        // Still holding on later polls: nothing changes.
        watcher.tick();
        watcher.tick();
        assert_eq!(world.stops(), vec!["binance".to_string()], "{holding}");

        // Flat: stopped and started at the tier the row states now.
        world.flat("binance#PERP");
        world.next_start(started("binance#PERP", Demo));
        watcher.tick();
        assert_eq!(
            world.stops(),
            vec!["binance".to_string(), "binance#PERP".to_string()],
            "{holding}"
        );
        assert_eq!(world.started().last().map(String::as_str), Some("binance#PERP"), "{holding}");
        assert_eq!(
            watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
            Some(&Some(Demo)),
            "{holding}"
        );
        assert!(watcher.held_twins.is_empty() && watcher.restart_held.is_empty(), "{holding}");
        assert_eq!(world.last_twin_flags().1, Vec::<String>::new(), "{holding}: no longer closing");
    }

    // The row going back to the old tier while it holds releases it, with nothing stopped.
    let (world, mut watcher) = node_running_a_live_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(parent_at(Demo, true, Some(5.0)));
    world.change();
    world.next_start(started("binance", Demo));
    watcher.tick();
    world.directory(parent_at(Live, true, Some(5.0)));
    world.change();
    world.next_start(started("binance", Live));
    watcher.tick();
    assert!(watcher.restart_held.is_empty() && watcher.held_twins.is_empty());
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
        Some(&Some(Live))
    );
    assert!(!world.stops().contains(&"binance#PERP".to_string()));
}

/// **A stated leverage on a labelled LIVE row is said once and asked of nobody** (re-review): the owner opened
/// the live twin only, so a hand-edited labelled live row that states a figure derives no twin, is not in the
/// watcher's twins, and its figure is ignored with an ERROR said ONCE (at the boot and at every later read of
/// the same row). The default live row that states one is the twin's parent and says nothing.
#[test]
fn a_figure_on_a_labelled_live_row_is_said_once_and_a_twins_parent_says_nothing() {
    let said = |watcher: &AccountFollowWatcher<Scripted>| {
        watcher.said.iter().filter(|key| key.starts_with("live-leverage-ignored:")).count()
    };
    let labelled = vike_secrets::AccountRow {
        label: Some("ALT".to_string()),
        ..default_row(5, Live, true, Some(7.0))
    };
    let world = Scripted::default();
    world.directory(parent_rows(vec![default_row(3, Live, true, None), labelled]));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#ALT"),
        ],
        Vec::new(),
    );
    assert!(watcher.said.contains("live-leverage-ignored:5:7"), "{:?}", watcher.said);
    assert!(watcher.twins.is_empty(), "no twin is derived from a labelled row");
    for _ in 0..3 {
        world.change();
        watcher.tick();
    }
    assert_eq!(said(&watcher), 1, "once, however often the rows are read");

    let (_, watcher) = node_running_a_live_lane_twin();
    assert_eq!(said(&watcher), 0, "the default live row's figure is the twin's");
}
