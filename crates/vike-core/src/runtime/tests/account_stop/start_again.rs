//! An account that starts again (its mounts repointed, its seed counted once) and an engine added under a halt.

use super::*;
use vike_order_sessions::OrderSessions;

/// A strategy MOUNTED on the account follows it across a stop and a start: it is bound to the new engine,
/// not left on the tombstone (which refuses everything it sends and never sees the new engine's events).
#[test]
fn a_mount_bound_to_a_stopped_account_is_repointed_when_the_account_starts_again() {
    let mut c = two_accounts(CoreConfig::default());
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    c.hot.mount_engine = vec![1, 0];
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    assert_eq!(c.hot.mount_engine, vec![1, 0], "while it is stopped the mount keeps its index");
    c.apply_account_change(AccountChange::add_engine(500.0, alt_engine("ETHUSDT")), 20);
    assert_eq!(
        c.hot.mount_engine,
        vec![2, 0],
        "the mount on the account follows it to the new engine"
    );
}

/// The stopped PRIMARY's seed is `CoreConfig::seed_cash`, not an entry of the list. When the account starts
/// again as a new engine its seed leaves the base with the old one, or the capital would be counted twice
/// for the rest of the process (decision 0169, slice S4): the latch's base, the published capital base and
/// the peak all follow.
#[test]
fn a_stopped_primary_that_starts_again_does_not_count_its_seed_twice() {
    let mut c = two_accounts(CoreConfig::default());
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    c.hot.config.seed_cash = 10_000.0;
    c.cold.latch.set_first_peak(Some(10_500.0));
    let stop_primary = stop_of(vike_model::accounts::account_keys::AccountLabel::Default);
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_primary }, 10);
    assert_eq!(c.hot.config.seed_cash, 10_000.0, "a stop alone is a zero step");

    c.apply_account_change(
        AccountChange::add_engine(
            10_000.0,
            engine_on(VENUE, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        ),
        20,
    );
    assert_eq!(c.hot.config.seed_cash, 0.0, "the stopped primary's seed left the base");
    assert_eq!(c.hot.extra_engines.last().map(|(seed, _)| *seed), Some(10_000.0));
    assert_eq!(
        c.latch_groups()[0].peak,
        Some(10_500.0),
        "-10000 for the old seed, +10000 for the new one"
    );
    let base = vike_math::summation::compensated_sum(
        std::iter::once(c.hot.config.seed_cash).chain(c.hot.extra_engines.iter().map(|(s, _)| *s)),
    );
    assert_eq!(base, 10_500.0, "the account's capital is in the base once");
}

/// A stopped account takes no more reconcile passes, so its held divergences could never clear and a confirm
/// would fold the venue's side into a shut book: they go with the stop, announcement state included, and
/// another account's stay.
#[test]
fn a_stopped_accounts_held_divergences_are_dropped_and_the_others_kept() {
    use crate::runtime::core_thread::ReconcileHeldAlert;
    use vike_execution::recon::ReconcileHeldId;
    use vike_model::ReconcileDivergenceKind;

    let mut c = two_accounts(CoreConfig::default());
    for (id, key) in [(1_u64, VENUE.word()), (2, ALT_KEY)] {
        let identity = ReconcileHeldId::new(
            VENUE.word(),
            vike_execution::testing::account_key(key),
            ReconcileDivergenceKind::OrphanLocalOrder,
            Some("o1"),
            "",
            &[],
        );
        c.cold.reconcile_announce.observe(
            vike_execution::testing::account_key(key),
            0,
            [identity.clone()].into_iter().collect(),
        );
        c.cold.reconcile_alerts.insert(
            id,
            ReconcileHeldAlert {
                venue: VENUE,
                route_key: vike_execution::testing::account_key(key),
                kind: ReconcileDivergenceKind::OrphanLocalOrder,
                detail: String::new(),
                detail_says: vike_execution::recon::NoteExecutionRecon::OrphanOrders {
                    count: 0,
                    sample: vike_errors::List::texts(Vec::<&str>::new()),
                }
                .kept(),
                proposed_events: Vec::new(),
                recover_orders: Vec::new(),
                orphan_position: None,
                confirm_refused: false,
                reported_order: None,
                resize_from: None,
                read_symbol: None,
                identity,
                raised_sequence: 0,
                filed_between_passes: false,
            },
        );
    }
    assert_eq!(
        (
            c.cold
                .reconcile_announce
                .held(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
            c.cold.reconcile_announce.held(vike_execution::testing::account_key(ALT_KEY))
        ),
        (1, 1)
    );

    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);

    assert_eq!(
        c.cold.reconcile_alerts.keys().copied().collect::<Vec<_>>(),
        vec![1],
        "only the other's stays"
    );
    assert_eq!(
        (
            c.cold
                .reconcile_announce
                .held(vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE)),
            c.cold.reconcile_announce.held(vike_execution::testing::account_key(ALT_KEY))
        ),
        (1, 0)
    );
    let dropped = said_note(&c, NoteCoreAccountId::StoppedReconcileDropped.word());
    assert_eq!(
        dropped.iter().map(|d| (param(d, "account"), param(d, "dropped"))).collect::<Vec<_>>(),
        [(ALT_KEY.to_string(), "1".to_string())],
        "{:?}",
        c.hot.recent
    );
}

/// A hot start never reopens risk the core has closed (decision 0169 item 8): an engine added while the
/// drawdown latch has put the core in `Reducing` starts `Reducing`, and one added while it is `Halted` starts
/// `Halted`.
#[test]
fn an_engine_added_under_a_closed_risk_state_starts_in_it() {
    for state in [TradingState::Reducing, TradingState::Halted] {
        let mut c = two_accounts(CoreConfig::default());
        c.cold.engine_door = Some(
            crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
        );
        c.hot.engine.trading_state = state;
        c.cold.node_floor = state; // the latch (or a node-wide halt) held the NODE, not only the primary
        let mut third = engine_on(VENUE, "SOLUSDT", RecordingClient::<OrderSessions>::default());
        third.route_key = vike_execution::testing::account_key("sim#THIRD");
        c.apply_account_change(AccountChange::add_engine(100.0, third), 20);
        let added = &c.hot.extra_engines.last().expect("the engine joined").1;
        assert_eq!(added.trading_state, state, "a new account never trades where the core may not");
    }
}

/// The link dead-man halts a VENUE, not the node (decision 0180): an account added while its venue is link-halted
/// joins the halt and is released with it on the venue's `Live`; an account of ANOTHER venue added while the
/// primary is link-halted does not inherit that halt as if it were node-wide.
#[test]
fn an_engine_added_under_a_venue_link_halt_follows_its_own_venue() {
    let mut c = two_accounts(dead_man(DeadManAction::CancelAllAndHalt));
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    trade_link(&mut c, "BTCUSDT", FeedStatus::Disconnected);
    c.sweep_link_deadman(100_000);
    assert_eq!(c.hot.engine.trading_state, TradingState::Halted, "the venue is link-halted");

    let mut same = engine_on(VENUE, "SOLUSDT", RecordingClient::<OrderSessions>::default());
    same.route_key = vike_execution::testing::account_key("sim#THIRD");
    c.apply_account_change(AccountChange::add_engine(100.0, same), 20);
    let added = &c.hot.extra_engines.last().expect("the engine joined").1;
    assert_eq!(
        added.trading_state,
        TradingState::Halted,
        "an account of the halted venue joins it"
    );

    let other = engine_on(Venue::User, "SOLUSDT", RecordingClient::<OrderSessions>::default());
    c.apply_account_change(AccountChange::add_engine(100.0, other), 21);
    let added = &c.hot.extra_engines.last().expect("the engine joined").1;
    assert_eq!(
        added.trading_state,
        TradingState::Active,
        "another venue's link is not its problem"
    );

    trade_link(&mut c, "BTCUSDT", FeedStatus::Live);
    c.sweep_link_deadman(100_100);
    for i in 0..=3 {
        assert_eq!(
            c.engine(i).trading_state,
            TradingState::Active,
            "engine {i} is released with the venue"
        );
    }
}

/// ⚠ **A trip for a venue this core runs NO engine for still halts that venue** (the review's finding 2): an
/// account of it hot-started after the trip, while the tripped window is still down, joins the halt instead of
/// starting `Active` behind a dead link, and is released with the venue's re-arm. The engines of the other
/// venue are never touched.
#[test]
fn an_engine_hot_started_after_a_trip_for_a_venue_with_no_engine_joins_the_halt() {
    const LONELY: Venue = Venue::User;
    let config = CoreConfig {
        clock: Box::new(|| 0),
        link_deadman: Some(DeadManLinkConfig {
            grace: std::time::Duration::from_millis(1000),
            action: DeadManAction::CancelAllAndHalt,
            venues: [VENUE, LONELY].into_iter().collect(),
            clock: None,
        }),
        ..Default::default()
    };
    let mut c = two_accounts(config);
    c.cold.engine_door = Some(
        crate::runtime::cold::account_change::engine_of_parcel::<RecordingClient<OrderSessions>>,
    );
    let link = |c: &mut CoreThread<RecordingClient<OrderSessions>>, status: FeedStatus| {
        c.dispatch(Ingest::StreamStatus(Box::new(StreamStatusUpdate {
            venue: LONELY,
            symbol: "BTCUSDT".into(),
            stream: vike_model::StreamWord::TradeLink,
            status,
        })));
    };

    link(&mut c, FeedStatus::Disconnected);
    c.sweep_link_deadman(100_000);
    assert!(c.engines_of_venue(LONELY).is_empty(), "PREMISE: no engine runs for the venue");
    assert!(
        c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(LONELY),
        "the trip is recorded"
    );
    for i in 0..=1 {
        assert_eq!(
            c.engine(i).trading_state,
            TradingState::Active,
            "engine {i}: another venue is spared"
        );
    }

    let late = engine_on(LONELY, "SOLUSDT", RecordingClient::<OrderSessions>::default());
    c.apply_account_change(AccountChange::add_engine(100.0, late), 20);
    let added = c.hot.extra_engines.len();
    assert_eq!(
        c.engine(added).trading_state,
        TradingState::Halted,
        "the late account joins the halt"
    );
    assert_eq!(
        c.engine(0).trading_state,
        TradingState::Active,
        "...and nobody else is halted with it"
    );

    link(&mut c, FeedStatus::Live);
    c.sweep_link_deadman(100_100);
    assert_eq!(
        c.engine(added).trading_state,
        TradingState::Active,
        "released with the venue's re-arm"
    );
    assert!(!c.cold.link_deadman.as_ref().expect("armed").is_venue_halted(LONELY));
}
