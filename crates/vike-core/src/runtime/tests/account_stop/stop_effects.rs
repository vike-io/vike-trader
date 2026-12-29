//! What a stop does: its own book cancelled, its index tombstoned, its link windows, and a start again as a new engine.

use super::*;
use vike_order_sessions::OrderSessions;

/// The stop cancels the stopped account's own book and nobody else's, tombstones its index, keeps the
/// engine, and lists the account NOT RUNNING with the reason it was given.
#[test]
fn a_stop_cancels_its_own_book_tombstones_the_index_and_lists_the_account() {
    let mut c = two_accounts(CoreConfig::default());
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);

    assert_eq!(c.hot.extra_engines[0].1.client.cancels, vec!["a1".to_string()]);
    assert!(c.hot.engine.client.cancels.is_empty(), "the other account's order is not touched");
    assert_eq!(*c.cold.retired_engines, vec![1]);
    assert_eq!(c.hot.extra_engines.len(), 1, "the engine stays in the list");
    assert!(
        c.hot
            .config
            .not_running
            .iter()
            .any(|nr| nr.route_key() == ALT_KEY && nr.reason == "account inactive")
    );
    assert!(c.is_retired(1) && !c.is_retired(0));
}

/// A second stop of the same account, and a stop of one that never ran, are notes and change nothing.
#[test]
fn a_repeated_or_unknown_stop_is_a_note() {
    let mut c = two_accounts(CoreConfig::default());
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 11);
    assert_eq!(*c.cold.retired_engines, vec![1], "tombstoned once");
    assert_eq!(c.hot.config.not_running.len(), 1, "listed once");

    let unknown = stop_of(
        vike_model::accounts::account_keys::AccountLabel::parse("NOPE").expect("a legal label"),
    );
    assert_eq!(unknown.route_key(), "sim#NOPE");
    c.apply_account_change(AccountChange::StopEngine { not_running: unknown }, 12);
    assert_eq!(*c.cold.retired_engines, vec![1]);
}

/// ⚠ The dead-man half. The stopped account's trade link was DOWN when it stopped; a link closed on
/// purpose never says `Live`, so without the stop forgetting that window the grace would expire into a
/// `CancelAllAndHalt` for the whole venue, the other account included.
#[test]
fn a_trade_link_outage_disclosed_before_the_stop_does_not_trip_the_venue_afterwards() {
    let mut c = two_accounts(dead_man(DeadManAction::CancelAllAndHalt));
    trade_link(&mut c, "ETHUSDT", FeedStatus::Disconnected);
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);

    c.sweep_link_deadman(100_000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "no halt for a link we closed");
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "and no venue-wide cancel of the other account"
    );
}

/// The control for the test above: the same outage WITHOUT the stop does trip, so the test above
/// passes because of the stop and not because the window never opened.
#[test]
fn the_same_outage_without_a_stop_does_trip_the_venue() {
    let mut c = two_accounts(dead_man(DeadManAction::CancelAllAndHalt));
    trade_link(&mut c, "ETHUSDT", FeedStatus::Disconnected);
    c.sweep_link_deadman(100_000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
}

/// The account's own trade-link transition, as its client files it beside the `StreamStatus`.
fn execution_link<C: ExecutionClient>(c: &mut CoreThread<C>, route_key: &str, up: bool) {
    c.dispatch(Ingest::TradeLink(Box::new(vike_execution::TradeLinkUpdate {
        route_key: vike_execution::testing::account_key(route_key),
        venue: VENUE,
        up,
        at_timestamp_ms: 0,
    })));
}

/// Both accounts on BTCUSDT (ONE `(venue, symbol)`, so ONE shared trade-link window), the window opened
/// DOWN, the exec link of `down` disclosed down too, then the ALT account stopped and the dead-man swept
/// well past its grace.
fn alt_stopped_over_a_shared_window(down: &str) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core_of(
        engine_on(VENUE, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        vec![(500.0, alt_engine("BTCUSDT"))],
        dead_man(DeadManAction::CancelAllAndHalt),
    );
    trade_link(&mut c, "BTCUSDT", FeedStatus::Disconnected);
    execution_link(&mut c, down, false);
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    c.sweep_link_deadman(100_000);
    c
}

/// Two accounts on ONE `(venue, symbol)` share one trade-link window. A window a RUNNING account of that key
/// still owns (its own link is disclosed down) is not forgotten by the other's stop: its `Live` closes it,
/// and a real outage must still trip.
#[test]
fn a_window_a_running_account_still_owns_is_kept() {
    let c = alt_stopped_over_a_shared_window(VENUE.word());
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted);
}

/// The other half of the shared key (decision 0169, slice S4): when the account that stays is UP, the window
/// can only be the stopped account's, and a link closed on purpose never says `Live`, so it is forgotten
/// instead of expiring into a `CancelAllAndHalt` for the survivor's venue.
#[test]
fn a_shared_window_the_surviving_account_does_not_own_is_forgotten() {
    let c = alt_stopped_over_a_shared_window(ALT_KEY);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "no halt for a link we closed");
    assert!(c.hot.engine.client.cancels.is_empty());
}

/// After a stop the venue has ONE running account: an order that names only the exchange is not
/// "ambiguous" any more, and the counts do not include the stopped engine.
#[test]
fn a_stopped_account_is_not_an_account_of_the_exchange() {
    let mut c = two_accounts(CoreConfig::default());
    assert_eq!(c.accounts_of_venue(VENUE), 2);
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    assert_eq!(c.accounts_of_venue(VENUE), 1);
    assert_eq!(c.engines_of_venue(VENUE), vec![0]);
    assert!(
        c.ambiguous_accounts(EngineRoute::Payload, VENUE).is_none(),
        "one running account is not an ambiguity"
    );
}

/// The account starts again: a NEW engine under the same route key. The lookup answers the new one, the
/// stopped one stays at its index, the duplicate guard accepts it, and its seed leaves the base while
/// the new seed enters it (the latch peak moves with both, so the restart is neither a new high nor a
/// drawdown).
#[test]
fn a_stopped_account_starts_again_as_a_new_engine_the_lookup_prefers() {
    let mut c = two_accounts(CoreConfig::default());
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    c.cold.latch.set_first_peak(Some(10_500.0));
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    assert_eq!(
        c.engine_index_for_route_key(vike_execution::testing::account_key(ALT_KEY)),
        Some(1),
        "a stopped engine stays reachable while nothing runs under its key"
    );

    c.apply_account_change(AccountChange::add_engine(500.0, alt_engine("ETHUSDT")), 20);
    assert_eq!(c.hot.extra_engines.len(), 2, "the list grew");
    assert_eq!(
        c.engine_index_for_route_key(vike_execution::testing::account_key(ALT_KEY)),
        Some(2)
    );
    assert_eq!(*c.cold.retired_engines, vec![1], "the old index stays a tombstone");
    assert_eq!(c.hot.extra_engines[0].0, 0.0, "the stopped engine's seed left the capital base");
    assert_eq!(c.hot.extra_engines[1].0, 500.0);
    assert_eq!(
        c.latch_groups()[0].peak,
        Some(10_500.0),
        "-500 for the old seed, +500 for the new one"
    );
    assert_eq!(c.accounts_of_venue(VENUE), 2);
    let started = said_note(&c, NoteCoreAccountId::Started.word());
    assert_eq!(started.len(), 1, "the restart is said: {:?}", c.hot.recent);
    assert!(
        said_note(&c, NoteCoreAccountId::AddRefusedRunning.word()).is_empty(),
        "…and not refused as a duplicate: {:?}",
        c.hot.recent
    );
}

/// A client that only records whether its detach began.
struct DetachFlag(Arc<std::sync::atomic::AtomicBool>);

impl ExecutionClient for DetachFlag {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        _request: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn begin_detach(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Phase two begins the detach of the STOPPED engine's client and no other, forgets the dead-man window a
/// link that dropped between the phases opened, and is a note for an account that was not stopped.
#[test]
fn a_detach_begins_only_the_stopped_clients_detach_and_closes_a_window_opened_in_between() {
    let flag = || Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (default_flag, alt_flag) = (flag(), flag());
    let mut alt = engine_on(VENUE, "ETHUSDT", DetachFlag(Arc::clone(&alt_flag)));
    alt.route_key = vike_execution::testing::account_key(ALT_KEY);
    let mut c = core_of(
        engine_on(VENUE, "BTCUSDT", DetachFlag(Arc::clone(&default_flag))),
        vec![(500.0, alt)],
        dead_man(DeadManAction::CancelAllAndHalt),
    );
    let began =
        |f: &Arc<std::sync::atomic::AtomicBool>| f.load(std::sync::atomic::Ordering::Relaxed);

    // A running account is not "stopped": a detach for it is a note and detaches nothing.
    c.apply_account_change(
        AccountChange::DetachEngine { route_key: vike_execution::testing::account_key(ALT_KEY) },
        5,
    );
    assert!(!began(&alt_flag) && !began(&default_flag));

    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    assert!(!began(&alt_flag), "phase one leaves the client attached");

    // The link drops between the two phases: a window opens that no `Live` will ever close.
    trade_link(&mut c, "ETHUSDT", FeedStatus::Disconnected);
    c.apply_account_change(
        AccountChange::DetachEngine { route_key: vike_execution::testing::account_key(ALT_KEY) },
        20,
    );
    assert!(began(&alt_flag), "phase two begins the stopped client's detach");
    assert!(!began(&default_flag), "and only that one");
    c.sweep_link_deadman(100_000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "the window was closed again");
}
