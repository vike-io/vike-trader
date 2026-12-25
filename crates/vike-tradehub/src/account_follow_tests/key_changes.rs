//! Slice S4: a key changed under a running account.

use super::*;

/// **A changed key is a warning on the RUNNING account and nothing else** (owner ruling 2026-10-17): it is
/// published, not repeated, not acted on (no stop, no start), kept when the gatewayhub cannot answer, ignored
/// for an account that does not run, and cleared when the account is restarted.
#[test]
fn a_key_changed_under_a_running_account_is_a_warning_and_a_restart_clears_it() {
    let (world, mut watcher) = node_running_two_accounts();

    // A commit that changes no key: the gatewayhub names nobody, and nothing is published.
    world.key_says(&[]);
    world.change();
    watcher.tick();
    assert!(world.key_warnings().is_empty());

    // The key of ALT is rotated in the database; an account that does not run is named too and is ignored.
    world.key_says(&["binance#ALT", "bybit"]);
    world.change();
    watcher.tick();
    assert_eq!(world.key_warnings(), vec![vec!["binance#ALT".to_string()]]);
    assert!(world.stops().is_empty(), "a changed key restarts nothing");
    assert!(world.started().is_empty());
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")),
        "the account keeps running"
    );

    // Later commits: the same answer is not published again, and an unanswered question changes nothing.
    world.key_says(&["binance#ALT"]);
    world.change();
    watcher.tick();
    world.key_unanswered();
    world.change();
    watcher.tick();
    assert_eq!(world.key_warnings().len(), 1, "said once: {:?}", world.key_warnings());

    // The operator restarts the account (deactivate, activate): the warning is gone as soon as it stops,
    // even though the gatewayhub still names it (it does not run), and the new session stays clear.
    world.rows(&alt_deactivated());
    world.key_says(&["binance#ALT"]);
    world.change();
    watcher.tick();
    assert_eq!(world.key_warnings().last(), Some(&Vec::new()));
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    world.next_start(started("binance#ALT", Demo));
    world.key_says(&[]);
    world.change();
    watcher.tick();
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert_eq!(world.key_warnings().last(), Some(&Vec::new()));
    assert_eq!(world.key_warnings().len(), 2, "raised, then cleared; nothing in between");
}

/// The warning also clears when the key goes back to the one the session started with (the gatewayhub stops
/// naming the account), and a second account can be raised beside the first.
#[test]
fn a_key_put_back_clears_the_warning_and_two_accounts_are_listed_in_order() {
    let (world, mut watcher) = node_running_two_accounts();
    world.key_says(&["binance#ALT"]);
    world.change();
    watcher.tick();
    world.key_says(&["binance#ALT", "binance"]);
    world.change();
    watcher.tick();
    assert_eq!(
        world.key_warnings().last(),
        Some(&vec!["binance".to_string(), "binance#ALT".to_string()])
    );
    world.key_says(&[]);
    world.change();
    watcher.tick();
    assert_eq!(world.key_warnings().last(), Some(&Vec::new()));
}
