//! A started account is reported as running only once its venue balance has landed (decision 0246).

use super::*;

/// **The watcher's start waits for the venue balance of the account it just started, and for nothing it never
/// announced.** An account no start announced a wait for (a `paper` account, a start with no reconcile leg) returns
/// at once even with a long bound; an announced one holds the start until its cell has landed.
///
/// KILL PROOF: make `await_first_balance` return at once and the second half finds a start that did not wait.
#[test]
fn the_start_waits_for_the_accounts_venue_balance_and_for_nothing_it_never_announced() {
    let facts = TradeLeaseRegistry::default();
    let stop = AtomicBool::new(false);

    let started = Instant::now();
    await_first_balance(
        &facts,
        vike_execution::testing::account_key("okx#ALT"),
        &stop,
        Duration::from_secs(60),
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "nothing was announced: nothing to wait for"
    );

    let cell = vike_tradehub_core::ReconcileFirstBalance::new();
    facts.engine_awaiting_balance(vike_execution::testing::account_key("okx#ALT"), &cell);
    let waited = std::thread::scope(|scope| {
        // Taken BEFORE the lander starts its 300 ms: taken after, a stall of this thread ate into the lower bound.
        let started = Instant::now();
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            cell.land();
        });
        await_first_balance(
            &facts,
            vike_execution::testing::account_key("okx#ALT"),
            &stop,
            Duration::from_secs(60),
        );
        started.elapsed()
    });
    assert!(
        waited >= Duration::from_millis(250),
        "the start did not wait for the balance: {waited:?}"
    );
    assert!(
        waited < Duration::from_secs(30),
        "and ended when it landed, not at the bound: {waited:?}"
    );
    assert_eq!(
        facts.awaiting_balance(vike_execution::testing::account_key("okx#ALT")),
        None,
        "the door is open"
    );
}

/// A venue that never answers costs the start its bound, not more; a stop request ends the wait at once; either
/// way the door keeps holding the account (by name, with the leg's reason) and the watcher moves on.
#[test]
fn the_start_gives_up_at_its_bound_and_at_a_stop_and_leaves_the_door_holding() {
    let facts = TradeLeaseRegistry::default();
    facts.engine_awaiting_balance(
        vike_execution::testing::account_key("okx#ALT"),
        &vike_tradehub_core::ReconcileFirstBalance::new(),
    );
    let stop = AtomicBool::new(false);

    let started = Instant::now();
    await_first_balance(
        &facts,
        vike_execution::testing::account_key("okx#ALT"),
        &stop,
        Duration::from_millis(200),
    );
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(200), "the bound was waited out: {waited:?}");
    assert!(waited < Duration::from_secs(30), "and no longer: {waited:?}");
    assert!(
        facts.awaiting_balance(vike_execution::testing::account_key("okx#ALT")).is_some(),
        "the door still holds the account"
    );

    stop.store(true, Ordering::SeqCst);
    let started = Instant::now();
    await_first_balance(
        &facts,
        vike_execution::testing::account_key("okx#ALT"),
        &stop,
        Duration::from_secs(300),
    );
    assert!(started.elapsed() < Duration::from_secs(5), "a stop request ends the wait at once");
}
