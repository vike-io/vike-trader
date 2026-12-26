//! Slice S3: the backoff retry, and the `live` gate.

use super::*;

/// The classification of a refusal: what is only a matter of time, and what only a change of the rows can
/// alter. An `adapter failed` is transient only right after this watcher's own stop of the account.
/// ⚠ **A commit that moved no account row is no news.** The settings database has one change counter, so a session-history
/// row, a `config set` or a venue setting all wake the watcher; it reads the rows and, finding them as they were, asks no
/// account again: a key the venue refused gets no more failed logins, and the backoff keeps its own clock
/// (`venue_backend/gateway.rs`: "nothing retries it by itself"). A hand edit of a row is still seen on the next poll.
#[test]
fn commits_that_move_no_account_row_start_nothing_and_leave_the_backoff_alone() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.change();
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    watcher.tick();
    assert_eq!(world.started().len(), 1);
    for _ in 0..50 {
        world.change();
        watcher.tick();
    }
    assert_eq!(world.started().len(), 1, "a venue's refusal: nothing retries it by itself");

    let (world, mut watcher) = node_with_a_second_demo_account();
    world.change();
    world.next_start(not_running(ArmingBlock::GatewayUnavailable));
    watcher.tick();
    world.advance(FIRST_POLL - Duration::from_secs(1));
    for _ in 0..50 {
        world.change();
        watcher.tick();
    }
    assert_eq!(world.started().len(), 1, "a commit asks nobody early");
    world.advance(Duration::from_secs(1));
    world.next_start(not_running(ArmingBlock::GatewayUnavailable));
    watcher.tick();
    assert_eq!(world.started().len(), 2, "the pause ran from the refusal: no commit reset it");

    // The rows moved: a hand edit of `account.active`, off and on. That is news, and it asks at once.
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    world.change();
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started().len(), 3);
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
}

/// An account the node booted without, for a reason it already stated, is not asked again by the first commit after the boot:
/// that commit comes within seconds (a session opening is one), and a refused key would get one more failed login per restart.
#[test]
fn the_first_commit_after_a_boot_that_knew_every_row_starts_nothing() {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    let refused = ArmingNotRunningView {
        account: AccountNamed::of("binance", alt()),
        tier: Some(Demo),
        reason: ArmingBlock::AdapterFailed.as_str().to_string(),
        block: Some(ArmingBlock::AdapterFailed),
        refusal_id: None,
    };
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        vec![refused],
    );
    world.change();
    watcher.tick();
    assert!(world.started().is_empty(), "{:?}", world.started());
}

/// **The operator's path: a refused account, then `vike-trader secrets set`.** A key replaced in place keeps its row, its
/// id and its name (`crates/vike-secrets/tests/reads/no_venue_keys_scope.rs`'s
/// `a_key_replaced_in_place_moves_nothing_this_scope_can_read`), so this process's rows do not move and only the
/// gatewayhub's counter does: fifty session-history commits start nothing, and one corrected key starts that account,
/// once, with no further step. Nothing here reads a value: [`AccountFollowKeyAnswer`] holds route keys and counters.
#[test]
fn a_key_replaced_in_place_starts_that_account_once_and_fifty_commits_start_nothing() {
    let commits = |world: &Scripted, watcher: &mut AccountFollowWatcher<Scripted>, n: usize| {
        for _ in 0..n {
            world.key_says(&[]);
            world.change();
            watcher.tick();
        }
    };
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.start_inputs_move("binance");
    world.start_inputs_move("binance#ALT");
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    commits(&world, &mut watcher, 1);
    assert_eq!(world.started(), vec!["binance#ALT".to_string()], "the first attempt");

    commits(&world, &mut watcher, 50);
    assert_eq!(world.started().len(), 1, "a commit that moved nothing starts nothing");

    world.start_inputs_move("binance");
    commits(&world, &mut watcher, 1);
    assert_eq!(world.started().len(), 1, "another account's key is not this one's");
    assert!(world.stops().is_empty(), "and a running account is not restarted by it");

    world.start_inputs_move("binance#ALT");
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    commits(&world, &mut watcher, 1);
    assert_eq!(world.started().len(), 2, "one rotated key, one start");
    commits(&world, &mut watcher, 50);
    assert_eq!(world.started().len(), 2, "refused again: it stands until the next move");

    world.start_inputs_move("binance#ALT");
    world.next_start(started("binance#ALT", Demo));
    commits(&world, &mut watcher, 1);
    assert_eq!(world.started().len(), 3);
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));

    world.start_inputs_move("binance#ALT");
    commits(&world, &mut watcher, 1);
    assert_eq!(world.started().len(), 3, "once it runs, a changed key is a warning, never a start");
}

/// The first commit after the boot can already be the corrected key: the boot's own answer is what it is compared with.
#[test]
fn a_key_replaced_by_the_first_commit_after_the_boot_is_seen() {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    let refused = ArmingNotRunningView {
        account: AccountNamed::of("binance", alt()),
        tier: Some(Demo),
        reason: ArmingBlock::AdapterFailed.as_str().to_string(),
        block: Some(ArmingBlock::AdapterFailed),
        refusal_id: None,
    };
    world.start_inputs_move("binance#ALT");
    world.key_says(&[]);
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        vec![refused],
    );
    world.start_inputs_move("binance#ALT");
    world.key_says(&[]);
    world.next_start(started("binance#ALT", Demo));
    world.change();
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
}

#[test]
fn only_a_matter_of_time_is_retried() {
    let soon = Some(Duration::from_secs(3));
    let late = Some(LEASE_CLOSE_GRACE + Duration::from_secs(1));
    assert!(is_transient(ArmingBlock::GatewayUnavailable, None));
    assert!(is_transient(ArmingBlock::FeedsUnavailable, None));
    assert!(is_transient(ArmingBlock::VenueUnreachable, None), "a gateway not up yet");
    assert!(is_transient(ArmingBlock::SdkAbsent, None), "an SDK not up yet");
    assert!(is_transient(ArmingBlock::AdapterFailed, soon), "its own lease was still closing");
    assert!(!is_transient(ArmingBlock::AdapterFailed, None), "the venue's own refusal stands");
    assert!(!is_transient(ArmingBlock::AdapterFailed, late), "past the grace it is the venue's");
    for permanent in [
        ArmingBlock::NoCredentials,
        ArmingBlock::LiveCredentialsAbsent,
        ArmingBlock::LiveSwitchOff,
        ArmingBlock::PreflightFailed,
        ArmingBlock::TierConflict,
        ArmingBlock::FeatureAbsent,
        ArmingBlock::AccountInactive,
    ] {
        assert!(!is_transient(permanent, soon), "{permanent:?} is a fact, not a delay");
    }
}

/// **A gatewayhub that does not answer is asked again on a backoff, with no change of the rows**: the
/// first pause is the late arm's `FIRST_POLL`, each one doubles, and none passes `MAX_POLL`. The account
/// starts the moment the gatewayhub answers, and the asking stops.
#[test]
fn a_refusal_for_want_of_the_gatewayhub_is_asked_again_on_a_backoff() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.change();
    world.next_start(not_running(ArmingBlock::GatewayUnavailable));
    watcher.tick();
    assert_eq!(world.started().len(), 1);

    // Nothing is due yet, and no row moved: nothing is asked.
    world.advance(FIRST_POLL - Duration::from_secs(1));
    watcher.tick();
    assert_eq!(world.started().len(), 1);

    // The first pause is up: asked again, refused again, and the next pause is twice as long.
    world.advance(Duration::from_secs(1));
    world.next_start(not_running(ArmingBlock::GatewayUnavailable));
    watcher.tick();
    assert_eq!(world.started().len(), 2);
    world.advance(FIRST_POLL);
    watcher.tick();
    assert_eq!(world.started().len(), 2, "5 s after a 10 s pause was ordered");
    world.advance(FIRST_POLL);
    world.next_start(not_running(ArmingBlock::GatewayUnavailable));
    watcher.tick();
    assert_eq!(world.started().len(), 3);

    // The pauses double 5, 10, 20 and stop at 30.
    for pause in [Duration::from_secs(20), MAX_POLL, MAX_POLL] {
        world.advance(pause - Duration::from_secs(1));
        watcher.tick();
        let before = world.started().len();
        world.advance(Duration::from_secs(1));
        world.next_start(not_running(ArmingBlock::GatewayUnavailable));
        watcher.tick();
        assert_eq!(world.started().len(), before + 1, "asked again after {pause:?}");
    }

    // The gatewayhub is back: the account starts, leaves the list, and nothing is asked afterwards.
    world.advance(MAX_POLL);
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert_eq!(world.last_published(), Some(Vec::new()));
    let asked = world.started().len();
    world.advance(MAX_POLL * 3);
    watcher.tick();
    assert_eq!(world.started().len(), asked, "an account that runs is not asked again");
}

/// An account the node booted without for want of the gatewayhub is asked for after `FIRST_POLL`, with no
/// change of the rows at all: the late-arm restart is not ordered for it any more.
#[test]
fn an_account_booted_without_the_gatewayhub_is_started_when_it_answers() {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    let waiting = vec![ArmingNotRunningView {
        account: AccountNamed::of("binance", alt()),
        tier: Some(Demo),
        reason: ArmingBlock::GatewayUnavailable.as_str().to_string(),
        block: Some(ArmingBlock::GatewayUnavailable),
        refusal_id: None,
    }];
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        waiting,
    );

    watcher.tick();
    assert!(world.started().is_empty(), "nothing is due at boot");
    world.advance(FIRST_POLL);
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert_eq!(world.last_published(), Some(Vec::new()), "it left the NOT RUNNING list");
}

/// The boot's NOT RUNNING row of `binance#ALT` with `block`.
fn booted_without(block: ArmingBlock) -> Vec<ArmingNotRunningView> {
    vec![ArmingNotRunningView {
        account: AccountNamed::of("binance", alt()),
        tier: Some(Demo),
        reason: block.as_str().to_string(),
        block: Some(block),
        refusal_id: None,
    }]
}

/// **An account whose VENUE COULD NOT BE REACHED at its adapter start (an IB Gateway that was down) is asked again on
/// the backoff until it starts** (owner 2026-11-15: it joins by itself when its venue connects; a node of such accounts
/// alone starts with no engine), with no change of the rows, at the boot and at every later attempt.
#[test]
fn an_account_whose_venue_was_unreachable_at_boot_is_asked_again_until_it_starts() {
    let world = Scripted::default();
    world.rows(&AdapterPolicy::default().with_account("binance", &alt(), Demo));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        Vec::new(),
        booted_without(ArmingBlock::VenueUnreachable),
    );

    watcher.tick();
    assert!(world.started().is_empty(), "nothing is due at boot");
    world.advance(FIRST_POLL);
    world.next_start(not_running(ArmingBlock::VenueUnreachable));
    watcher.tick();
    assert_eq!(world.started().len(), 1, "asked once: still unreachable");
    world.advance(FIRST_POLL * 2);
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started().len(), 2, "asked again on the backoff: {:?}", world.started());
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert_eq!(world.last_published(), Some(Vec::new()), "it left the NOT RUNNING list");
}

/// **A refusal is asked again ONCE when its venue's instrument list is refreshed** (owner 2026-11-16: list refreshes are
/// manual, `vike-trader data catalog refresh`; a start reads the list, so a symbol it lacked can be there now): never by
/// the clock, once per refresh at once, and the account joins at the refresh that holds its symbol.
#[test]
fn a_refused_account_is_asked_again_once_when_its_venues_list_is_refreshed() {
    let write_list = |world: &Scripted, at: u64| {
        world.0.lock().unwrap().lists.insert(
            "binance".to_string(),
            std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(at),
        );
    };
    let world = Scripted::default();
    world.rows(&AdapterPolicy::default().with_account("binance", &alt(), Demo));
    write_list(&world, 1);
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        Vec::new(),
        booted_without(ArmingBlock::AdapterFailed),
    );
    for _ in 0..5 {
        world.advance(MAX_POLL);
        watcher.tick();
    }
    assert!(world.started().is_empty(), "parked: the clock asks nothing");

    // A refresh whose list still lacks the symbol: asked once, at once, and parked again.
    write_list(&world, 2);
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    watcher.tick();
    assert_eq!(world.started().len(), 1, "asked at the refresh: {:?}", world.started());
    for _ in 0..5 {
        world.advance(MAX_POLL);
        watcher.tick();
    }
    assert_eq!(world.started().len(), 1, "and not again before the next refresh");

    // The next refresh holds the symbol: the account joins.
    write_list(&world, 3);
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started().len(), 2);
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
}

/// **A REFUSAL parks** (owner 2026-11-15: a real refusal is said once and never asked again by a timer): an account the
/// boot met refused by the venue (`adapter failed`: a key it declined) or by the preflight is NOT asked by the clock,
/// however long the node runs, and one that turns from unreachable to refused stops being asked at that answer.
#[test]
fn a_refused_account_is_not_asked_again_by_the_clock() {
    for refusal in [ArmingBlock::AdapterFailed, ArmingBlock::PreflightFailed] {
        let world = Scripted::default();
        world.rows(&AdapterPolicy::default().with_account("binance", &alt(), Demo));
        let mut watcher =
            AccountFollowWatcher::new(world.clone(), Vec::new(), booted_without(refusal));
        for _ in 0..20 {
            world.advance(MAX_POLL);
            watcher.tick();
        }
        assert!(world.started().is_empty(), "{refusal:?} parks: {:?}", world.started());
    }
    // Unreachable at the boot, then the venue answers and REFUSES the key: asked no more after that answer.
    let world = Scripted::default();
    world.rows(&AdapterPolicy::default().with_account("binance", &alt(), Demo));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        Vec::new(),
        booted_without(ArmingBlock::VenueUnreachable),
    );
    world.advance(FIRST_POLL);
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    watcher.tick();
    assert_eq!(world.started().len(), 1);
    for _ in 0..20 {
        world.advance(MAX_POLL);
        watcher.tick();
    }
    assert_eq!(world.started().len(), 1, "a refusal parks: {:?}", world.started());
    assert_eq!(
        world.last_published().and_then(|list| list.first().and_then(|nr| nr.block)),
        Some(ArmingBlock::AdapterFailed),
        "it stays NOT RUNNING with the venue's refusal"
    );
}

/// A boot refusal that is NOT the gatewayhub's (no credentials, a price feed held for the restart path) is
/// not asked again by the clock.
#[test]
fn an_account_booted_without_credentials_is_not_asked_by_the_clock() {
    let world = Scripted::default();
    world.rows(&AdapterPolicy::default().with_account("binance", &alt(), Demo));
    let waiting = vec![ArmingNotRunningView {
        account: AccountNamed::of("binance", alt()),
        tier: Some(Demo),
        reason: ArmingBlock::NoCredentials.as_str().to_string(),
        block: Some(ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let mut watcher = AccountFollowWatcher::new(world.clone(), Vec::new(), waiting);
    world.advance(MAX_POLL * 10);
    watcher.tick();
    assert!(world.started().is_empty());
}

/// **Switching an account off and on within seconds works.** The stop begins the old lease's close; a start
/// 3 s later can meet that lease still held and is refused `adapter failed`. That refusal is retried (the
/// account was stopped by this watcher moments ago) and the account runs once the lease is gone, with no
/// further change of the rows.
#[test]
fn an_account_switched_off_and_on_within_seconds_starts_when_its_old_lease_is_gone() {
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#ALT".to_string()]);

    world.advance(Duration::from_secs(3));
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    world.change();
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    watcher.tick();
    assert_eq!(world.started().len(), 1, "the first start met the closing lease");
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));

    world.advance(FIRST_POLL);
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started().len(), 2, "asked again on the backoff, with no row change");
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert_eq!(world.last_published(), Some(Vec::new()));
}

/// The same refusal with no stop of ours behind it (a lease another client holds), or long after the
/// stop, is the venue's own and stands until the rows change: nothing loops on it.
#[test]
fn an_adapter_refusal_that_is_not_a_closing_lease_is_not_retried() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.change();
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    watcher.tick();
    world.advance(MAX_POLL * 10);
    watcher.tick();
    assert_eq!(world.started().len(), 1, "never stopped here: a lease held elsewhere");

    // Stopped here, but the grace has run out by the time it is started again.
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    world.advance(LEASE_CLOSE_GRACE + Duration::from_secs(1));
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    world.change();
    world.next_start(not_running(ArmingBlock::AdapterFailed));
    watcher.tick();
    world.advance(MAX_POLL * 10);
    watcher.tick();
    assert_eq!(world.started().len(), 1);
}

/// A permanent refusal is not retried, whatever the clock says.
#[test]
fn a_permanent_refusal_is_not_retried_by_the_clock() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.change();
    world.next_start(not_running(ArmingBlock::LiveCredentialsAbsent));
    watcher.tick();
    world.advance(MAX_POLL * 10);
    watcher.tick();
    assert_eq!(world.started().len(), 1);
}

/// A backoff running out follows nothing but the accounts that are due: it stops no account, reports no
/// difference, and an account deactivated meanwhile is simply not asked.
#[test]
fn a_backoff_asks_only_the_due_accounts_and_not_one_deactivated_meanwhile() {
    let (world, mut watcher) = node_running_two_accounts();
    // `ALT` is running, `ALT2` is refused for want of the gatewayhub.
    let alt2 = AccountLabel::parse("ALT2").expect("a legal label");
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo)
            .with_account("binance", &alt2, Demo),
    );
    world.change();
    world.next_start(HotAccountStart::NotRunning(ArmingNotRunning {
        venue: "binance".to_string(),
        account: alt2,
        tier: Some(Demo),
        block: ArmingBlock::GatewayUnavailable,
    }));
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#ALT2".to_string()]);

    // The operator deactivates `ALT2`, but no commit is seen (no change signal): the clock alone
    // follows nothing but the due account, and that one is no longer wanted.
    world.rows(&with_inactive_row(
        AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
        "binance",
        &alt2,
        Demo,
    ));
    world.advance(FIRST_POLL);
    watcher.tick();
    assert!(world.stops().is_empty(), "a backoff stops nothing");
    assert_eq!(world.started().len(), 1, "an account whose row went inactive is not asked");
    assert!(watcher.retry.is_empty(), "and its retry is dropped");
}

/// `flags.tradehub_live` off: a `live` account is NOT RUNNING `flags.tradehub_live off` and the world is
/// never asked to start it (the switch stops, it never demotes), nor is it retried; a `demo` account is
/// not affected by the switch.
#[test]
fn a_live_account_is_not_started_while_the_live_switch_is_off() {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Live),
    );
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        Vec::new(),
    )
    .with_live_switch(false);
    world.change();
    watcher.tick();
    assert!(world.started().is_empty(), "the world was never asked");
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].route_key(), "binance#ALT");
    assert_eq!(listed[0].tier, Some(Live));
    assert_eq!(listed[0].reason, ArmingBlock::LiveSwitchOff.as_str());
    world.advance(MAX_POLL * 4);
    watcher.tick();
    assert!(world.started().is_empty(), "and the clock does not ask either");
}

/// The same account with the switch on is started, at its own tier.
#[test]
fn a_live_account_is_started_while_the_live_switch_is_on() {
    let world = Scripted::default();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Live),
    );
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        Vec::new(),
    );
    world.change();
    world.next_start(started("binance#ALT", Live));
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
        Some(&Some(Live))
    );
}

/// **A hot start tells the door the ceiling of the engine it built, from the rows it built it from**
/// (the door used to answer from the boot's rows both ways: an account that gained a cap was refused,
/// one that lost it stayed admitted). Only a start that built an engine says anything.
#[test]
fn a_started_engine_tells_the_door_its_own_ceiling() {
    let capped = AdapterPolicy::default()
        .with_account_row(vike_secrets::AccountRow {
            id: 1,
            venue: "binance".to_string(),
            tier: Live,
            label: Some("ALT".to_string()),
            venue_account_id: None,
            parent_id: None,
            active: true,
            last_verified_at: None,
            max_exposure: vike_secrets::AccountRowMaxExposure::new(5000.0),
            leverage: None,
            symbol: Some("BTCUSDT".to_string()),
            margin_mode: None,
            facts: Default::default(),
        })
        .accounts;
    let uncapped = AdapterPolicy::default().with_account("binance", &alt(), Live).accounts;
    let facts = TradeLeaseRegistry::default();
    facts.bind_exposure_cap(|_| true);
    // What the door reads WHILE the start runs (the engine is not visible yet): the new engine's own answer.
    let during = std::cell::Cell::new(None);
    let note = |policy_cap, rows: &AccountDirectory, outcome: HotAccountStart| {
        start_with_cap(Some(&facts), policy_cap, rows, "binance", &alt(), || {
            during.set(Some(
                facts.exposure_cap_armed(vike_execution::testing::account_key("binance#ALT")),
            ));
            outcome
        });
    };

    note(false, &uncapped, not_running(ArmingBlock::AdapterFailed));
    assert_eq!(during.get(), Some(false), "announced before the start, from the rows it uses");
    assert!(
        facts.exposure_cap_armed(vike_execution::testing::account_key("binance#ALT")),
        "no engine was built: the previous answer is back"
    );
    note(true, &uncapped, HotAccountStart::AlreadyRunning);
    assert_eq!(during.get(), Some(true));
    assert!(
        facts.exposure_cap_armed(vike_execution::testing::account_key("binance#ALT")),
        "and again after a start that built nothing"
    );
    let before = facts.generation(vike_execution::testing::account_key("binance#ALT"));

    note(false, &uncapped, started("binance#ALT", Live));
    assert!(
        !facts.exposure_cap_armed(vike_execution::testing::account_key("binance#ALT")),
        "the engine has no ceiling, whatever the boot saw"
    );
    note(true, &uncapped, started("binance#ALT", Live));
    assert!(
        facts.exposure_cap_armed(vike_execution::testing::account_key("binance#ALT")),
        "the box-wide row arms every engine"
    );
    note(false, &capped, started("binance#ALT", Live));
    assert!(
        facts.exposure_cap_armed(vike_execution::testing::account_key("binance#ALT")),
        "the account's own row arms it"
    );
    assert!(
        facts.generation(vike_execution::testing::account_key("binance#ALT")) > before,
        "every start moves the account's generation"
    );
}
