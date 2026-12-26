//! The late-currency heal.

use super::*;

/// The WARN events of `events` that name `key`.
fn warns_about<'a>(
    events: &'a [vike_log::capture::CapturedEvent],
    key: &str,
) -> Vec<&'a vike_log::capture::CapturedEvent> {
    events.iter().filter(|e| e.level == tracing::Level::WARN && e.message.contains(key)).collect()
}

/// **An account the venue stated the currency of AFTER its engine started without it is stopped and started
/// again, when it holds nothing, with no row changed.** It is the toggle's own path (publish the NOT RUNNING entry
/// first, stop, settle, start through the code every start runs), run for ONE account: the other keeps running
/// untouched, and the request is taken once.
#[test]
fn a_flat_account_whose_worker_asked_is_stopped_and_started_again_with_no_row_changed() {
    let (world, mut watcher) = node_running_two_accounts();
    world.asks_remount("binance#ALT");
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();

    assert_eq!(world.stops(), vec!["binance#ALT".to_string()], "only the account asked for");
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
    assert_eq!(
        world.log(),
        vec![
            "publish".to_string(),
            "stop:binance#ALT".to_string(),
            "settle:binance#ALT".to_string(),
            "publish".to_string()
        ],
        "refuse first (publish the list), stop, settle, start (the list loses it)"
    );
    assert_eq!(world.publication(0)[0].reason, RefusalTradehubNotRunning::Remount.to_string());
    assert_eq!(
        crate::test_support::kept_word(world.publication(0)[0].refusal_id.as_ref()),
        Some("tradehub.not_running.remount"),
        "its own sentence's id, not the stop's"
    );
    assert!(world.last_published().expect("published").is_empty(), "it runs again");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
        Some(&Some(Demo))
    );
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance")),
        Some(&Some(Demo)),
        "the other account is untouched"
    );
    assert!(world.pending_remounts().is_empty(), "the request was taken");

    watcher.tick();
    assert_eq!(world.stops().len(), 1, "taken once: a later poll starts nothing again");
}

/// **A position or a live order blocks it, and the operator is told ONCE.** The stop would cancel the resting
/// orders and leave the position with nothing watching it, so the engine keeps running as it is; a second request
/// (the worker is done after one, but the key is said once whatever asks) says nothing more.
#[test]
fn an_account_that_holds_a_position_or_a_live_order_is_not_started_again_and_is_warned_about_once()
{
    for holding in ["position", "resting order"] {
        let (world, mut watcher) = node_running_two_accounts();
        if holding == "position" {
            world.holds("binance#ALT", "BTCUSDT", 0.5);
        } else {
            world.rests("binance#ALT");
        }
        world.asks_remount("binance#ALT");
        let (_, first) = vike_log::capture::captured(|| watcher.tick());

        let said = warns_about(&first, "binance#ALT");
        assert_eq!(said.len(), 1, "{holding}: one WARN: {first:?}");
        assert!(
            said[0].message.contains("account.active"),
            "{holding}: it tells the operator what to do"
        );
        assert!(
            world.stops().is_empty() && world.started().is_empty(),
            "{holding}: nothing touched"
        );
        assert_eq!(
            watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
            Some(&Some(Demo)),
            "{holding}"
        );
        assert_eq!(world.publications(), 0, "{holding}: not listed as NOT RUNNING");
        assert!(world.pending_remounts().is_empty(), "{holding}: the request was taken");

        world.asks_remount("binance#ALT");
        let (_, again) = vike_log::capture::captured(|| watcher.tick());
        assert!(warns_about(&again, "binance#ALT").is_empty(), "{holding}: said once: {again:?}");
        assert!(world.stops().is_empty(), "{holding}");
    }
}

/// **An engine whose start would be refused for a restart is not stopped**: it would not come back. Said once,
/// with the reason, and the engine keeps running.
#[test]
fn an_account_the_mount_cannot_start_again_keeps_running_and_the_reason_is_said_once() {
    let (world, mut watcher) = node_running_two_accounts();
    world.refuses_remount("fxcm's price feed was not wired at boot");
    world.asks_remount("binance#ALT");
    let (_, events) = vike_log::capture::captured(|| watcher.tick());
    let said = warns_about(&events, "binance#ALT");
    assert_eq!(said.len(), 1, "{events:?}");
    assert!(said[0].message.contains("price feed was not wired at boot"), "{said:?}");
    assert!(world.stops().is_empty() && world.started().is_empty());
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
        Some(&Some(Demo))
    );
}

/// **A request for an account that does not run is left alone**: the watcher takes requests only for the engines it
/// knows run, and a new start of the account forgets one an older lease left (`late_currency::forget_remount`).
#[test]
fn a_request_for_an_account_that_does_not_run_stops_and_starts_nothing() {
    let (world, mut watcher) = node_running_two_accounts();
    world.asks_remount("binance#NOBODY");
    watcher.tick();
    assert!(world.stops().is_empty() && world.started().is_empty());
    assert_eq!(world.pending_remounts(), vec!["binance#NOBODY".to_string()]);
}

/// **A start the old lease's close still blocks is the tier restart's own case**: `adapter failed` within the
/// grace of the stop is a matter of time, so the account is NOT RUNNING with the reason and asked again on the
/// backoff, and it runs when the lease is gone.
#[test]
fn a_start_refused_while_the_old_lease_closes_is_asked_again_on_the_backoff() {
    let (world, mut watcher) = node_running_two_accounts();
    world.asks_remount("binance#ALT");
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    watcher.tick();
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    let listed = world.last_published().expect("published");
    assert_eq!(listed[0].reason, ArmingBlock::AdapterFailed.as_str());

    world.advance(FIRST_POLL);
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started().len(), 2, "asked again once the pause had passed");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
        Some(&Some(Demo))
    );
}

/// **The restarts are bounded.** A start that meets a transient login conflict right after the teardown lands on an
/// assumed currency again, arms the watch again, and the next ask that hears the pound would restart the account
/// again, each time refusing its orders for the length of a start. Two asks inside `REMOUNT_WINDOW` make ONE
/// restart (the second is ignored with one WARN), an ask after the window is accepted again, and past
/// `REMOUNT_MAX` accepted restarts nothing is accepted whatever the time.
#[test]
fn restarts_for_a_late_currency_are_bounded_in_time_and_in_number() {
    let (world, mut watcher) = node_running_two_accounts();
    let ask = |world: &Scripted, watcher: &mut AccountFollowWatcher<Scripted>| {
        world.asks_remount("binance#ALT");
        world.next_start(started("binance#ALT", Demo));
        vike_log::capture::captured(|| watcher.tick()).1
    };

    ask(&world, &mut watcher);
    assert_eq!(world.stops().len(), 1, "the first is accepted");

    // Inside the window: ignored, said once.
    world.advance(REMOUNT_WINDOW / 2);
    let second = ask(&world, &mut watcher);
    assert_eq!(world.stops().len(), 1, "two asks inside the window are one restart");
    let said = warns_about(&second, "binance#ALT");
    assert_eq!(said.len(), 1, "{second:?}");
    assert!(said[0].message.contains("already started the account again 1 time"), "{said:?}");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
        Some(&Some(Demo)),
        "it keeps running"
    );

    // After the window: accepted again, twice more, and then never.
    world.advance(REMOUNT_WINDOW);
    ask(&world, &mut watcher);
    assert_eq!(world.stops().len(), 2);
    world.advance(REMOUNT_WINDOW * 2);
    ask(&world, &mut watcher);
    assert_eq!(world.stops().len(), REMOUNT_MAX, "the cap is reached");
    world.advance(REMOUNT_WINDOW * 100);
    let capped = ask(&world, &mut watcher);
    assert_eq!(
        world.stops().len(),
        REMOUNT_MAX,
        "past the cap nothing is accepted whatever the time"
    );
    assert_eq!(warns_about(&capped, "binance#ALT").len(), 1, "{capped:?}");
}

/// A core that is gone during the stop ends the watcher, as for any stop.
#[test]
fn the_core_going_away_during_a_remount_ends_the_watcher() {
    let (world, mut watcher) = node_running_two_accounts();
    world.0.lock().unwrap().stop_outcomes.push_back(HotAccountStop::CoreGone);
    world.asks_remount("binance#ALT");
    watcher.tick();
    assert!(watcher.done());
    assert!(world.started().is_empty());
}
