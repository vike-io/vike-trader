//! The trade link, the venue path and the two reconcile waits, and the publish and its clock.

use super::*;

/// The account's trade link going down or coming back, stamped `at_ms` by its producer.
fn trade_link(c: &mut Core, route_key: &str, up: bool, at_ms: i64) {
    c.dispatch(Ingest::TradeLink(Box::new(vike_execution::TradeLinkUpdate {
        route_key: vike_execution::testing::account_key(route_key),
        venue: vike_execution::testing::account_key(route_key).venue,
        up,
        at_timestamp_ms: at_ms,
    })));
}

/// The account's trade link saying it may have lost events at `at_ms` (a new gatewayhub epoch, a ring gap).
fn missed(c: &mut Core, route_key: &str, at_ms: i64) {
    fact(
        c,
        Fact::EventsMissed { route_key: vike_execution::testing::account_key(route_key), at_ms },
    );
}

/// **Rows 15 and 20.** The trade link down reads `GatewayLinkDown`; back up it reads `Active` at once, on an account that
/// has had a pass too: a resume the gatewayhub's ring served lost nothing. Only a link that may have LOST events
/// (`EventsMissed`: a new gatewayhub epoch, a ring gap) makes an account that has had a pass wait for the next
/// (`AwaitingReconcile`); an account with no reconcile leg (reconcile off, paper) never waits.
#[test]
fn the_trade_link_reads_gateway_link_down_and_only_a_link_that_missed_events_awaits_a_pass() {
    let mut c = two(CoreConfig::default());
    pass(&mut c, SIM.word(), 0);
    trade_link(&mut c, SIM.word(), false, 500);
    trade_link(&mut c, ALT.word(), false, 500);
    assert_eq!(said(&c, 0), (Halted, Some(Cause::GatewayLinkDown)));
    assert_eq!(said(&c, 1), (Halted, Some(Cause::GatewayLinkDown)));
    trade_link(&mut c, SIM.word(), true, 1_000);
    trade_link(&mut c, ALT.word(), true, 1_000);
    assert_eq!(said(&c, 0), (Active, None), "a resume the ring served waits for nothing");
    assert_eq!(said(&c, 1), (Active, None));

    missed(&mut c, SIM.word(), 1_200);
    missed(&mut c, ALT.word(), 1_200);
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::AwaitingReconcile)));
    assert_eq!(said(&c, 1), (Active, None), "no leg, no wait");
    pass(&mut c, SIM.word(), 1_200);
    assert_eq!(said(&c, 0), (Active, None));
    assert_eq!(own_states(&c), [Active, Active]);
}

/// **THE RACE of the owner's ruling 2**: a pass FETCHED before the reconnect and DELIVERED after it says nothing of
/// what landed while the link was down, so it ends no wait; nor does a pass that cannot say when it began; the first
/// pass begun at or after the link came back does. A second outage before that pass moves the mark on.
#[test]
fn a_pass_fetched_before_the_reconnect_and_delivered_after_it_ends_no_wait() {
    let mut c = two(CoreConfig::default());
    pass(&mut c, SIM.word(), 0);
    trade_link(&mut c, SIM.word(), false, 500);
    trade_link(&mut c, SIM.word(), true, 1_000);
    missed(&mut c, SIM.word(), 1_000);
    pass(&mut c, SIM.word(), 900); // fetched while the link was down, landed now
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::AwaitingReconcile)), "fetched before");
    let unstamped = ReconcileReports { fetch_started_ms: None, ..reports_of(SIM.word(), 5_000) };
    command(&mut c, Command::ReconcileReports(Box::new(unstamped)));
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::AwaitingReconcile)), "says no start");

    // Another outage before the pass: the wait is for a pass begun after the LATER recovery.
    trade_link(&mut c, SIM.word(), false, 1_100);
    trade_link(&mut c, SIM.word(), true, 2_000);
    missed(&mut c, SIM.word(), 2_000);
    pass(&mut c, SIM.word(), 1_500);
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::AwaitingReconcile)), "after the first only");
    pass(&mut c, SIM.word(), 2_000);
    assert_eq!(said(&c, 0), (Active, None));
}

/// **Rows 16 and 19.** The venue path down reads `VenueLinkDown` over a first balance still owed; back up, the account
/// waits for a pass (both waits stand; the one declared later is said); a pass begun before the path came back pays
/// the first balance and leaves the reconnect's wait, and one begun after it ends both.
#[test]
fn the_venue_path_reads_venue_link_down_and_a_pass_after_it_ends_the_waits() {
    let mut c = two(CoreConfig::default());
    fact(
        &mut c,
        Fact::FirstBalancePending {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        },
    );
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::AwaitingFirstBalance)));
    fact(
        &mut c,
        Fact::VenueLink {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
            up: false,
            at_ms: 100,
        },
    );
    assert_eq!(said(&c, 1), (Halted, Some(Cause::VenueLinkDown)));
    fact(
        &mut c,
        Fact::VenueLink {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
            up: true,
            at_ms: 500,
        },
    );
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::AwaitingReconcile)), "both waits stand");
    pass(&mut c, ALT.word(), 400);
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::AwaitingReconcile)), "begun before the path");
    assert!(!c.hot.status.engines[1].first_pass_owed, "the first balance is paid by any pass");
    pass(&mut c, ALT.word(), 500);
    assert_eq!(said(&c, 1), (Active, None));
    assert_eq!(own_states(&c), [Active, Active]);
}

/// **Row 19.** A first-balance fact that arrives BEHIND its pass is stale and wedges nothing.
#[test]
fn a_first_balance_fact_after_the_pass_is_ignored() {
    let mut c = two(CoreConfig::default());
    pass(&mut c, SIM.word(), 0);
    fact(
        &mut c,
        Fact::FirstBalancePending {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(SIM),
        },
    );
    assert_eq!(said(&c, 0), (Active, None));
}

/// **`since_ms` moves only when `(state, cause)` changes**, to the core's dispatch clock; the publish carries each
/// engine's status on its block.
#[test]
fn since_moves_only_at_a_change_and_the_publish_carries_the_status() {
    let (mut c, clock) = two_at(CoreConfig::default(), alt_engine());
    clock.store(1_000, AtomicOrdering::Relaxed);
    account(&mut c, ALT.word(), Halted);
    clock.store(2_000, AtomicOrdering::Relaxed);
    fact(&mut c, Fact::HaltFile { engaged: false });
    let status = c.engine_status(1).expect("an engine");
    assert_eq!((status.state(), status.since_ms()), (Halted, 1_000), "nothing changed at 2 000");
    clock.store(3_000, AtomicOrdering::Relaxed);
    fact(
        &mut c,
        Fact::OrdersHeld {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        },
    );
    let status = c.engine_status(1).expect("an engine");
    assert_eq!(
        (status.cause(), status.since_ms()),
        (Some(Cause::OrdersHeld), 3_000),
        "both lift by the operator: the cause declared later stands"
    );

    let snap = publish_now(&mut c);
    let published = snap.portfolio.venues[1].trading_status.expect("the core says it");
    assert_eq!(published, status);
    let alt = vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT);
    assert_eq!(published.route(), Some(alt));
    assert_eq!(snap.portfolio.venues[1].trading_state, Halted, "the engine's own state beside it");
    let primary = snap.portfolio.venues[0].trading_status.expect("the core says it");
    assert_eq!((primary.state(), primary.cause()), (Active, None));
}

/// **`since_ms` is the dispatch's clock, never an engine's `now_ms`** (which a strategy's order resets to its event's
/// time): a writer that refreshes after such an order still stamps the dispatch's reading.
#[test]
fn since_is_the_dispatch_clock_not_an_engines_now_ms() {
    let (mut c, clock) = two_at(CoreConfig::default(), alt_engine());
    clock.store(5_000, AtomicOrdering::Relaxed);
    fact(&mut c, Fact::HaltFile { engaged: false }); // a dispatch at 5 000 that changes nothing
    c.hot.engine.now_ms = 42; // what a strategy's order writes: the time of the event that caused it
    c.raise_trading_state(Reducing);
    let status = c.engine_status(0).expect("an engine");
    assert_eq!((status.cause(), status.since_ms()), (Some(Cause::DrawdownLatch), 5_000));
}

/// **The wire never says 0**: a status that has stood since the assembly (which reads no clock) is published with the
/// dispatch reading of the first publish, the engines' and the mounts' alike, and keeps it.
#[test]
fn a_status_that_stood_since_the_assembly_is_published_with_the_first_dispatch_clock() {
    let mount = crate::testkit::mount_of(SIM, "BTCUSDT", "1m", Box::new(Idle));
    let config = CoreConfig { strategy: Some(mount), ..Default::default() };
    let (mut c, clock) = two_at(config, alt_engine());
    assert_eq!(c.engine_status(0).expect("an engine").since_ms(), 0, "the assembly reads no clock");
    clock.store(7_000, AtomicOrdering::Relaxed);
    fact(&mut c, Fact::HaltFile { engaged: false });
    let snap = publish_now(&mut c);
    for block in &snap.portfolio.venues {
        assert_eq!(block.trading_status.expect("said").since_ms(), 7_000, "{}", block.venue);
    }
    assert_eq!(c.mount_status(0).expect("a mount").since_ms(), 7_000);
    clock.store(9_000, AtomicOrdering::Relaxed);
    fact(&mut c, Fact::HaltFile { engaged: false });
    let snap = publish_now(&mut c);
    assert_eq!(snap.portfolio.venues[0].trading_status.expect("said").since_ms(), 7_000, "kept");
}

/// **A pass whose balance read FAILED keeps the first-balance wait** (0246's door keeps refusing then, and a status
/// that read `Active` would admit what the door refuses); a late `FirstBalancePending` is not stale over it; the next
/// pass that reads the balance ends it.
#[test]
fn a_pass_whose_balance_read_failed_keeps_awaiting_first_balance() {
    let mut c = two(CoreConfig::default());
    fact(
        &mut c,
        Fact::FirstBalancePending {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        },
    );
    let failed = ReconcileReports { balance_failed: true, ..reports_of(ALT.word(), 100) };
    command(&mut c, Command::ReconcileReports(Box::new(failed)));
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::AwaitingFirstBalance)), "the balance failed");
    fact(
        &mut c,
        Fact::FirstBalancePending {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(ALT),
        },
    );
    assert_eq!(said(&c, 1), (Reducing, Some(Cause::AwaitingFirstBalance)), "not stale");
    pass(&mut c, ALT.word(), 200);
    assert_eq!(said(&c, 1), (Active, None), "the balance landed");
}

/// **A pass that BEGAN after the recovery and landed BEFORE its fact owes nothing** (the fact rides the account's lane
/// through the forwarder, the pass the driver's straight onto the core's): the order the two arrive in does not cost a
/// reconcile interval. A later recovery than that pass still waits.
#[test]
fn a_pass_begun_after_the_recovery_that_lands_first_ends_the_wait_before_it_starts() {
    let mut c = two(CoreConfig::default());
    pass(&mut c, SIM.word(), 0);
    pass(&mut c, SIM.word(), 1_500); // the poked pass, fetched after the recovery, ahead of its fact
    missed(&mut c, SIM.word(), 1_000);
    assert_eq!(said(&c, 0), (Active, None), "the pass already answered it");
    missed(&mut c, SIM.word(), 2_000);
    assert_eq!(said(&c, 0), (Reducing, Some(Cause::AwaitingReconcile)), "a later recovery waits");
}
