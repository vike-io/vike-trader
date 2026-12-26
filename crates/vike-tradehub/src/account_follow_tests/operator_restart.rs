//! The operator's restart of one account (decision 0314), over the scripted world.

use super::*;

/// **The operator's restart of a NOT RUNNING account asks it again NOW, once, whatever parked it** (decision 0314): a
/// refusal the venue answered parks the account (no loop of failed logins), and nothing in the store moves when the
/// venue is fixed outside it; the operator's ask starts it through the one start path, and no other account is touched.
#[test]
fn an_operator_restart_asks_a_parked_account_again_once_and_touches_no_other() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    world.change();
    watcher.tick();
    assert_eq!(world.started(), ["binance#ALT"], "the first attempt, refused");
    world.change();
    watcher.tick();
    assert_eq!(world.started().len(), 1, "a refusal parks: nothing asks it again by itself");

    world.next_start(started("binance#ALT", Demo));
    let asked = world.asks_restart("binance#ALT", false);
    watcher.tick();
    assert_eq!(world.started(), ["binance#ALT", "binance#ALT"], "asked again, once");
    assert_eq!(answered(&asked), AccountRestartOutcome::Started);
    assert!(world.stops().is_empty(), "nothing was stopped: {:?}", world.stops());
    assert!(world.session_restarts().is_empty(), "no session was restarted");
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance")));
}

/// …and one that is still refused stays NOT RUNNING with the new reason, which the operator is answered with.
#[test]
fn an_operator_restart_that_is_refused_again_answers_the_reason() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    world.change();
    watcher.tick();
    world.next_start(not_running(ArmingBlock::VenueUnreachable));
    let asked = world.asks_restart("binance#ALT", false);
    watcher.tick();
    let AccountRestartOutcome::NotRunning(reason) = answered(&asked) else {
        panic!("a refused start is answered with its reason")
    };
    assert_eq!(reason, ArmingBlock::VenueUnreachable.as_str());
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
}

/// **A RUNNING account's restart restarts its venue SESSION and nothing else** (В1): no stop, no start, no other
/// account's session.
#[test]
fn an_operator_restart_of_a_running_account_restarts_its_session_alone() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    let asked = world.asks_restart("binance", false);
    watcher.tick();
    assert_eq!(answered(&asked), AccountRestartOutcome::SessionRestarting);
    assert_eq!(world.session_restarts(), ["binance"]);
    assert!(world.stops().is_empty() && world.started().is_empty(), "{:?}", world.log());
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance")));
}

/// A session restart that would strand a resting order (a Polymarket account's) is refused, and no session is touched;
/// one the lease could not begin is refused in the lease's words.
#[test]
fn a_session_restart_that_would_strand_an_order_or_that_the_lease_refuses_is_refused() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.0.lock().unwrap().strands_orders = true;
    let asked = world.asks_restart("binance", false);
    watcher.tick();
    assert!(
        matches!(
            answered(&asked),
            AccountRestartOutcome::Refused(RefusalTradehubAccountRestart::StrandsOrders { .. })
        ),
        "refused"
    );
    assert!(world.session_restarts().is_empty());

    world.0.lock().unwrap().strands_orders = false;
    world.0.lock().unwrap().session_restart_error = Some("update the gatewayhub".to_string());
    let asked = world.asks_restart("binance", false);
    watcher.tick();
    let AccountRestartOutcome::Refused(refusal) = answered(&asked) else { panic!("refused") };
    assert!(refusal.to_string().contains("update the gatewayhub"), "{refusal}");
}

/// **An ENGINE restart is refused while the account holds anything** (В1): the new engine would not inherit the old
/// one's book, so a stop would cancel its orders and leave the position unwatched. Nothing is stopped.
#[test]
fn an_engine_restart_is_refused_while_the_account_holds_anything() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.holds("binance", "BTCUSDT", 0.5);
    let asked = world.asks_restart("binance", true);
    watcher.tick();
    assert!(
        matches!(
            answered(&asked),
            AccountRestartOutcome::Refused(RefusalTradehubAccountRestart::HoldsSomething { .. })
        ),
        "a position"
    );
    assert!(world.stops().is_empty() && world.started().is_empty(), "{:?}", world.log());

    world.flat("binance");
    world.rests("binance");
    let asked = world.asks_restart("binance", true);
    watcher.tick();
    assert!(matches!(answered(&asked), AccountRestartOutcome::Refused(_)), "a resting order too");
    assert!(world.stops().is_empty());
}

/// **A flat account's ENGINE restart stops it, settles, and starts it again**, listed with the operator's words
/// meanwhile, and answered `EngineRestarted`.
#[test]
fn an_engine_restart_of_a_flat_account_stops_then_starts_it() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.next_start(started("binance", Demo));
    let asked = world.asks_restart("binance", true);
    watcher.tick();
    assert_eq!(answered(&asked), AccountRestartOutcome::EngineRestarted);
    assert_eq!(world.stops(), ["binance"]);
    assert_eq!(world.started(), ["binance"]);
    let log = world.log();
    let stop = log.iter().position(|l| l == "stop:binance").expect("stopped");
    let settle = log.iter().position(|l| l == "settle:binance").expect("settled");
    assert!(stop < settle, "the start follows the settled stop: {log:?}");
    let restarting = world
        .publication(0)
        .into_iter()
        .find(|nr| nr.route_key() == "binance")
        .expect("listed while it restarts");
    assert_eq!(
        crate::test_support::kept_word(restarting.refusal_id.as_ref()),
        Some("tradehub.not_running.operator_restart")
    );
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance")));
}

/// **A restart arms nothing**: an account whose row is inactive is refused in words, and nothing is started.
#[test]
fn a_restart_arms_nothing_an_inactive_row_is_refused() {
    let world = Scripted::default();
    world.rows(&with_inactive_row(
        AdapterPolicy::default().with_account("binance", &AccountLabel::Default, Demo),
        "binance",
        &alt(),
        Demo,
    ));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        Vec::new(),
    );
    let asked = world.asks_restart("binance#ALT", false);
    watcher.tick();
    let AccountRestartOutcome::Refused(refusal) = answered(&asked) else { panic!("refused") };
    assert!(matches!(refusal, RefusalTradehubAccountRestart::RowDoesNotRun { .. }), "{refusal:?}");
    assert!(refusal.to_string().contains("a restart arms nothing"), "{refusal}");
    assert!(world.started().is_empty(), "{:?}", world.started());
    assert!(world.session_restarts().is_empty());
}
