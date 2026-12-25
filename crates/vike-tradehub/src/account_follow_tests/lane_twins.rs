//! The lane twin: a derived row that vanishes.

use super::*;

fn only_the_default_row() -> AdapterPolicy {
    AdapterPolicy::default().with_account("binance", &AccountLabel::Default, Demo)
}

/// **A FLAT lane twin whose derived row is gone is stopped like a deactivated account.** The twin exists
/// only while its parent states a leverage; un-stating it removes the row from the view, and "no row" is
/// otherwise never a stop (`a_running_account_whose_row_stopped_saying_so_keeps_running`). Left running it
/// would keep trading a perpetual lane the operator took the figure away from. And it is listed with the
/// reason that is true (`lane_twin_stopped_why`), not "account inactive" about an active account.
#[test]
fn a_flat_lane_twin_whose_derived_row_vanished_is_stopped() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.directory(account_three(None));
    world.change();
    watcher.tick();

    assert_eq!(world.stops(), vec!["binance#PERP".to_string()], "the twin, and only the twin");
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].route_key(), "binance#PERP");
    assert_eq!(
        listed[0].reason,
        "the perp lane is not running: state a leverage on the binance demo account to start it"
    );
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance")),
        "the spot engine keeps running"
    );
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP")));
    assert!(watcher.twins.is_empty() && watcher.held_twins.is_empty());
    assert!(world.started().is_empty(), "a stop starts nothing");
}

/// **F1: clearing the leverage must not strand a position.** A twin that holds a position (or a live order,
/// a resting stop-loss) when its row vanishes stays UP, as the tier it runs at: nothing is cancelled, no
/// lease is closed, nothing is listed NOT RUNNING, so a flatten, a market exit and a cancel still reach it.
#[test]
fn a_lane_twin_that_holds_a_position_or_an_order_stays_up_when_its_row_vanishes() {
    for holding in ["position", "resting stop-loss"] {
        let (world, mut watcher) = node_running_a_lane_twin();
        if holding == "position" {
            world.holds("binance#PERP", "BTCUSDT.P", 0.5);
        } else {
            world.rests("binance#PERP");
        }
        world.directory(account_three(None));
        world.change();
        watcher.tick();

        assert!(world.stops().is_empty(), "{holding}: nothing is stopped");
        assert_eq!(world.publications(), 0, "{holding}: nothing is listed NOT RUNNING");
        assert!(
            watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP")),
            "{holding}: still running"
        );
        assert_eq!(
            watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
            Some(&Some(Demo)),
            "{holding}: as its tier"
        );
        assert!(
            watcher.held_twins.contains_key(&vike_execution::testing::account_key("binance#PERP")),
            "{holding}: said and tracked"
        );
        assert!(world.started().is_empty());

        // Later polls with the rows unchanged and the twin still holding change nothing either.
        watcher.tick();
        watcher.tick();
        assert!(world.stops().is_empty(), "{holding}: still held");
    }
}

/// …and the poll it is flat, with no row change at all, it stops (the rows do not move when a position
/// closes), listed with the perp-lane reason; a flat twin that is stopped is forgotten, so stating the
/// leverage again starts a NEW engine.
#[test]
fn a_kept_up_lane_twin_stops_by_itself_once_it_is_flat() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.rests("binance#PERP");
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty());

    // The position closed but the stop-loss still rests: still held.
    world.0.lock().unwrap().positions.clear();
    watcher.tick();
    assert!(world.stops().is_empty(), "a resting order is exposure too");

    world.flat("binance#PERP");
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#PERP".to_string()]);
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert!(
        listed[0].reason.starts_with("the perp lane is not running:"),
        "{:?}",
        listed[0].reason
    );
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP")));
    assert!(watcher.held_twins.is_empty() && watcher.twins.is_empty());
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance")),
        "the spot engine is untouched"
    );

    // The leverage is stated again: a new engine under the same key.
    world.directory(account_three(Some(5.0)));
    world.change();
    world.next_start(started("binance#PERP", Demo));
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#PERP".to_string()]);
    assert!(
        watcher.twins.contains(&vike_execution::testing::account_key("binance#PERP")),
        "a started twin is known as one"
    );
}

/// The ERROR is repeated every minute while the twin holds, and only then (the stamp moves).
#[test]
fn a_kept_up_lane_twin_is_said_again_every_minute() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    let first = watcher.held_twins[&vike_execution::testing::account_key("binance#PERP")];
    world.advance(TWIN_HELD_REPEAT / 2);
    watcher.tick();
    assert_eq!(
        watcher.held_twins[&vike_execution::testing::account_key("binance#PERP")],
        first,
        "not before the minute"
    );
    world.advance(TWIN_HELD_REPEAT);
    watcher.tick();
    assert!(
        watcher.held_twins[&vike_execution::testing::account_key("binance#PERP")] > first,
        "said again after the minute"
    );
    assert!(world.stops().is_empty());
}

/// The leverage is stated again while the twin is kept up: it is released, the row is the twin's again,
/// and being flat later stops nothing.
#[test]
fn a_kept_up_lane_twin_is_released_when_its_row_returns() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    assert!(watcher.held_twins.contains_key(&vike_execution::testing::account_key("binance#PERP")));

    world.directory(account_three(Some(8.0)));
    world.change();
    watcher.tick();
    assert!(watcher.held_twins.is_empty(), "no longer a vanished twin");
    world.flat("binance#PERP");
    watcher.tick();
    assert!(world.stops().is_empty(), "its row is back: flat or not, it runs");
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP")));
}

/// **A kept-up twin's ENGINE is HELD closing-only** (`Command::HoldAccount`), so a strategy MOUNTED on it
/// cannot open exposure while the operator closes it, and ONLY that engine: the message names the twin's route
/// key, once per edge (not every poll, because the hold lives in the core and a node-wide `resume` cannot
/// loosen it), and is released when the row returns.
#[test]
fn a_kept_up_lane_twin_is_held_once_and_released_when_its_row_returns() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    let twin = "binance#PERP".to_string();
    assert_eq!(world.holds_sent(), vec![(twin.clone(), true)]);
    watcher.tick();
    watcher.tick();
    assert_eq!(world.holds_sent().len(), 1, "sent once per edge, not every poll");

    world.directory(account_three(Some(8.0)));
    world.change();
    watcher.tick();
    assert_eq!(
        world.holds_sent(),
        vec![(twin.clone(), true), (twin, false)],
        "the row is back: the engine is released"
    );
    watcher.tick();
    assert_eq!(world.holds_sent().len(), 2);
}

/// A twin that goes flat is STOPPED (a different engine would be born), and a stopped engine is told
/// nothing: no release is sent into the engine that is going away. A flat twin whose row vanished was never
/// held, so it is told nothing at all.
#[test]
fn a_twin_that_goes_flat_is_stopped_and_told_nothing_more() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    assert_eq!(world.holds_sent().len(), 1);
    world.flat("binance#PERP");
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#PERP".to_string()]);
    assert_eq!(world.holds_sent().len(), 1, "no release into the stopped engine");
    assert!(watcher.held_told.is_empty(), "and nothing is remembered about it");

    let (world, mut watcher) = node_running_a_lane_twin();
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#PERP".to_string()]);
    assert!(world.holds_sent().is_empty(), "a flat twin was never held");
}

/// **The RESTART case** (main's tier-restart deferral): a twin whose tier flip waits for it to be flat is held
/// while it holds something; the poll it is flat the watcher stops it and STARTS it again at the new tier in
/// the same pass. The restarted engine is a NEW engine, born with no hold, and is told NOTHING (the old
/// engine's hold went with it): no release is sent into it, and the old release is not mistaken for it.
#[test]
fn a_restarted_twin_is_a_new_engine_and_is_told_nothing() {
    let (world, mut watcher) = node_running_a_live_lane_twin();
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(parent_at(Demo, true, Some(5.0)));
    world.change();
    world.next_start(started("binance", Demo));
    watcher.tick();
    assert!(
        watcher.restart_held.contains_key(&vike_execution::testing::account_key("binance#PERP"))
    );
    assert_eq!(world.holds_sent(), vec![("binance#PERP".to_string(), true)], "held while it holds");

    world.flat("binance#PERP");
    world.next_start(started("binance#PERP", Demo));
    watcher.tick();
    assert_eq!(world.started().last().map(String::as_str), Some("binance#PERP"), "restarted");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#PERP")),
        Some(&Some(Demo))
    );
    assert_eq!(
        world.holds_sent(),
        vec![("binance#PERP".to_string(), true)],
        "the new engine is told nothing: no release, no second hold"
    );
    assert!(watcher.held_told.is_empty());
}

/// A core that is gone ends the watcher, like a stop or a start against it, and the twin is not recorded as
/// told (so a send that failed is not mistaken for one that landed).
#[test]
fn a_gone_core_ends_the_watcher_when_it_is_told_to_hold_a_twin() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.0.lock().unwrap().core_gone = true;
    world.holds("binance#PERP", "BTCUSDT.P", 0.5);
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    assert!(watcher.done(), "the core is gone");
    assert!(watcher.held_told.is_empty());
}

/// **The refusal says why.** The entry a stopped twin is listed with is what the control door quotes
/// (`not_running_refusal`): the perp lane is not running and what to do about it, never "account inactive".
#[test]
fn the_refusal_for_a_stopped_lane_twin_says_the_perp_lane_is_not_running() {
    use vike_tradehub_client::wire::{CommandWire, OrderRequestWire};
    let (world, mut watcher) = node_running_a_lane_twin();
    world.directory(account_three(None));
    world.change();
    watcher.tick();
    let listed = world.last_published().expect("published");
    // a client's pre-minted id: the door reads the account off the LOWERED command, which refuses an empty one first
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
    assert!(
        said.contains(
            "the perp lane is not running: state a leverage on the binance demo account to start it"
        ),
        "{said}"
    );
    assert!(!said.contains("account inactive"), "{said}");
}

/// **What a bare venue is counted by reaches the door at the boot, at every read, and the moment the rows cannot be
/// read**, and the door is told again when they can be, though no row moved.
#[test]
fn the_door_hears_what_the_rows_configure_and_when_they_cannot_be_read() {
    let told = |world: &Scripted| world.0.lock().unwrap().configured.clone().expect("told");
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("bybit", &AccountLabel::parse("DEMO").expect("a label"), Demo)
            .with_account("bybit", &AccountLabel::parse("LIVE").expect("a label"), Live)
            .with_account("deribit", &AccountLabel::Default, Demo),
    );
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("deribit")],
        Vec::new(),
    );
    let rows = told(&world).expect("the rows read");
    let bybit = ["bybit#DEMO".to_string(), "bybit#LIVE".to_string()];
    assert_eq!(rows["bybit"], bybit);
    assert_eq!(rows["deribit"], ["deribit".to_string()]);
    assert!(!rows.contains_key("okx"), "a venue with no row has no phantom default account");

    world.0.lock().unwrap().changes.push_back(Err("the database is locked".to_string()));
    watcher.tick();
    assert_eq!(told(&world), Err("the database is locked".to_string()));
    // It reads again with no row moved: the door is told all the same.
    watcher.tick();
    assert_eq!(told(&world).expect("read again")["bybit"], bybit);

    // A table this box does not have is no count either.
    let world = Scripted::default();
    world.0.lock().unwrap().accounts = AccountDirectory::unread();
    let _ = AccountFollowWatcher::new(world.clone(), Vec::new(), Vec::new());
    assert!(told(&world).is_err(), "a table that was never read counts nothing");

    // A derived twin is no row.
    let (world, watcher) = node_running_a_lane_twin();
    drop(watcher);
    let rows = told(&world).expect("the rows read");
    assert_eq!(rows["binance"], ["binance".to_string()]);
}

/// The rule is the twin's alone: an operator's own labelled account whose row vanished still runs (an
/// absent row is not a statement the watcher acts on) EVEN IF it spells the twin's label (the label is not
/// the marker), and a table nobody could read stops NOTHING, the twin included.
#[test]
fn only_a_derived_lane_twin_is_stopped_by_an_absent_row_and_never_by_an_unreadable_table() {
    // A real labelled account: kept running, as before.
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(&only_the_default_row());
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty());
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));

    // A real account that spells the twin's label (a store written before the label was reserved): the
    // rows never DERIVED it, so its vanished row is an absent row like any other.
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
    world.rows(&only_the_default_row());
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty(), "a real PERP account is not a twin");
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP")));

    // The twin, over a table that was never read.
    let (world, mut watcher) = node_running_a_lane_twin();
    world.0.lock().unwrap().accounts = AccountDirectory::unread();
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty(), "an unread table is not an answer");
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP")));
}

/// A real account row under the label of a twin that RUNS (added by hand while the twin was up): the twin
/// stood down in the view, the engine runs on the parent's keys under the real account's key. Nothing is
/// stopped or started, and it is said once.
#[test]
fn a_real_row_under_a_running_twins_label_is_said_and_changes_nothing() {
    let (world, mut watcher) = node_running_a_lane_twin();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &perp(), Demo),
    );
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty() && world.started().is_empty());
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#PERP")));
    assert!(watcher.said.contains("twin-label-taken:binance#PERP"));
}

/// **Only a DERIVED lane twin has its price lane opened at its start** (`warm_twin_price`): the twin's own
/// symbol is on no mount, so nothing else prices it before the first order. The rows MARK the derived row,
/// so the spot engine, another venue, a twin whose leverage is not stated and a real account that merely
/// spells the label are all left to the door.
#[test]
fn only_a_derived_lane_twin_has_its_price_lane_opened_at_its_start() {
    let derived = account_three(Some(5.0));
    assert_eq!(derived_twin_symbol(&derived, "binance", &perp()).as_deref(), Some("BTCUSDT.P"));
    assert_eq!(derived_twin_symbol(&derived, "binance", &AccountLabel::Default), None, "spot");
    assert_eq!(derived_twin_symbol(&derived, "binance", &alt()), None, "another account");
    assert_eq!(derived_twin_symbol(&derived, "bybit", &perp()), None, "another venue");
    assert_eq!(
        derived_twin_symbol(&account_three(None), "binance", &perp()),
        None,
        "no leverage stated: no twin is derived"
    );
    let real = AdapterPolicy::default()
        .with_account("binance", &AccountLabel::Default, Demo)
        .with_account("binance", &perp(), Demo)
        .accounts;
    assert_eq!(derived_twin_symbol(&real, "binance", &perp()), None, "a real PERP account");
}
