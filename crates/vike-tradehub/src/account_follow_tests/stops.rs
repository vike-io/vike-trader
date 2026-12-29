//! Slice S2: the stop.

use super::*;

/// The headline: `active = 0` on a running account stops THAT account and nothing else, and the account
/// is on the published NOT RUNNING list BEFORE the core is told (so the control edge refuses its orders
/// from the first frame), with the reason the arming table gives for an inactive row.
#[test]
fn a_running_account_whose_row_went_inactive_is_listed_first_and_then_stopped() {
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();

    assert_eq!(world.stops(), vec!["binance#ALT".to_string()], "only the deactivated account");
    assert_eq!(
        world.log(),
        vec![
            "publish".to_string(),
            "stop:binance#ALT".to_string(),
            "settle:binance#ALT".to_string()
        ],
        "refuse first (publish the list), then stop, then settle"
    );
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].route_key(), "binance#ALT");
    assert_eq!(listed[0].reason, ArmingBlock::AccountInactive.as_str());
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance")),
        "the other account keeps running"
    );
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert!(world.started().is_empty(), "a stop starts nothing");
}

/// The account stays stopped through later commits that change nothing about it, and starts again,
/// as a start, when its row says active.
#[test]
fn a_stopped_account_stays_stopped_and_starts_again_when_its_row_says_active() {
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    assert_eq!(world.stops().len(), 1);

    // Any later commit (another row, a credential) re-reads the rows: the stopped account is not
    // stopped twice and not started.
    world.change();
    watcher.tick();
    assert_eq!(world.stops().len(), 1, "stopped once");
    assert!(world.started().is_empty());
    assert_eq!(world.publications(), 1, "and the list was not republished");

    // Active again: a normal start, which takes it off the list and lifts the stop.
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Demo),
    );
    world.change();
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
    assert_eq!(world.last_published(), Some(Vec::new()));
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert!(watcher.stopped.is_empty());

    // And it can be stopped again: the bookkeeping did not wedge on the first stop.
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#ALT".to_string(); 2]);
}

/// Deactivating the `demo` row of an account that keeps a `paper` row ACTIVE answers `paper`: the account's
/// tier is now `paper` (slice S4). It is stopped and STARTED at the paper tier in the same pass, listed with
/// the tier it comes back at in between, and a later commit that changes nothing about it does nothing.
#[test]
fn deactivating_the_last_non_paper_row_beside_a_paper_row_restarts_the_account_as_paper() {
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(&with_inactive_row(
        AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Paper),
        "binance",
        &alt(),
        Demo,
    ));
    world.change();
    world.next_start(started("binance#ALT", Paper));
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#ALT".to_string()]);
    assert_eq!(
        world.started(),
        vec!["binance#ALT".to_string()],
        "and started again at the new tier"
    );
    let between = world.publication(0);
    assert_eq!(between[0].reason, "tier changed, restarting at `paper`");
    assert_eq!(between[0].tier, Some(Paper), "the tier its remaining row states");
    assert_eq!(
        world.log(),
        vec![
            "publish".to_string(),
            "stop:binance#ALT".to_string(),
            "settle:binance#ALT".to_string(),
            "publish".to_string()
        ],
        "listed, stopped, settled (the old session is gone), then started and delisted"
    );
    assert_eq!(world.last_published(), Some(Vec::new()));
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
        Some(&Some(Paper))
    );

    world.change();
    watcher.tick();
    assert_eq!(world.stops().len(), 1, "an account that runs at its row's tier is left alone");
    assert_eq!(world.started().len(), 1);
}

/// A tier changed IN PLACE on a running account (`demo` to `live`) is the same: stop, then start at the tier the
/// row states, with the start's own gates. The account never keeps the old tier.
#[test]
fn a_tier_changed_in_place_is_a_stop_and_a_start_at_the_new_tier() {
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Live),
    );
    world.change();
    world.next_start(started("binance#ALT", Live));
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#ALT".to_string()]);
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
    assert_eq!(world.publication(0)[0].reason, "tier changed, restarting at `live`");
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#ALT")),
        Some(&Some(Live))
    );
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance")),
        Some(&Some(Demo)),
        "the other account is untouched"
    );
    assert_eq!(world.stops().len(), 1);
}

/// A restart that the new tier's gates refuse leaves THAT account NOT RUNNING with the reason - not at the old
/// tier and not at a stand-in. A refusal that is only a closing lease is asked again.
#[test]
fn a_restart_the_new_tier_refuses_is_not_running_with_the_reason() {
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account("binance", &alt(), Live),
    );
    world.change();
    world.next_start(HotAccountStart::NotRunning(ArmingNotRunning {
        venue: "binance".to_string(),
        account: alt(),
        tier: Some(Live),
        block: ArmingBlock::NoCredentials,
    }));
    watcher.tick();
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    let listed = world.last_published().expect("published");
    assert_eq!(listed[0].reason, ArmingBlock::NoCredentials.as_str());
    // Credentials are a fact about the row, not about time: nothing is asked again by the clock.
    world.advance(MAX_POLL * 4);
    watcher.tick();
    assert_eq!(world.started().len(), 1);
}

/// A writer's kick makes the next slice tick even though the poll is not due, and is taken once.
#[test]
fn a_kick_wakes_the_watcher_before_the_poll_is_due() {
    assert!(!tick_due(POLL, false), "no kick, poll not due: no tick");
    assert!(tick_due(Duration::ZERO, false), "the poll is due");
    kick();
    assert!(take_kick(), "a kick is waiting");
    assert!(tick_due(POLL, true), "a kicked slice ticks at once");
}

/// A `live` account is stopped by the same rule: the stop is the safe direction, and it does not look
/// at the tier the account ran at.
#[test]
fn a_live_account_is_stopped_the_same_way() {
    let world = Scripted::default();
    world.rows(&with_inactive_row(AdapterPolicy::default(), "bybit", &AccountLabel::Default, Live));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("bybit")],
        Vec::new(),
    );
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["bybit".to_string()]);
}

/// The absence of an answer is not an instruction to stop: a table with no row for a running account
/// is reported and the account keeps running. A stop is decided on a positive statement of the rows.
#[test]
fn no_row_is_reported_and_never_stops_an_account() {
    let (world, mut watcher) = node_running_two_accounts();
    world.rows(&AdapterPolicy::default());
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty());
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance"))
            && watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT"))
    );
}

/// A position the account holds is named in the reason, and nothing is closed: the stop still goes.
#[test]
fn a_position_open_at_the_venue_is_named_in_the_reason_and_the_stop_still_goes() {
    let (world, mut watcher) = node_running_two_accounts();
    world.holds("binance#ALT", "BTCUSDT", 0.5);
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#ALT".to_string()]);
    let reason = world.last_published().expect("published")[0].reason.clone();
    assert_eq!(reason, "account inactive; position open at venue: BTCUSDT 0.5");
}

/// Several deactivations in one commit are one batch: every account is listed and told to stop first, then
/// the bounded wait for the cancels is made ONCE and the accounts are detached together (a slow venue costs
/// one wait, not one per account), and a core that is gone settles nothing.
#[test]
fn several_deactivations_in_one_commit_are_settled_in_one_batch() {
    let world = Scripted::default();
    let bob = AccountLabel::parse("BOB").expect("a legal label");
    let inactive = |id: i64, label: &AccountLabel| vike_secrets::AccountRow {
        id,
        venue: "binance".to_string(),
        tier: Demo,
        label: label.text().map(str::to_string),
        venue_account_id: None,
        parent_id: None,
        active: false,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: Some("BTCUSDT".to_string()),
        margin_mode: None,
        facts: Default::default(),
    };
    let running = AdapterPolicy::default()
        .with_account("binance", &AccountLabel::Default, Demo)
        .with_account("binance", &alt(), Demo)
        .with_account("binance", &bob, Demo);
    world.rows(&running);
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![
            vike_execution::testing::account_key("binance"),
            vike_execution::testing::account_key("binance#ALT"),
            vike_execution::testing::account_key("binance#BOB"),
        ],
        Vec::new(),
    );
    world.rows(
        &AdapterPolicy::default()
            .with_account("binance", &AccountLabel::Default, Demo)
            .with_account_row(inactive(100, &alt()))
            .with_account_row(inactive(101, &bob)),
    );
    world.change();
    watcher.tick();
    assert_eq!(world.stops(), vec!["binance#ALT".to_string(), "binance#BOB".to_string()]);
    assert_eq!(world.0.lock().unwrap().settled, vec![2], "one settle for the whole commit");
    let log = world.log();
    let settle_at = log.iter().position(|l| l.starts_with("settle:")).expect("settled");
    assert!(
        log.iter().rposition(|l| l.starts_with("stop:")) < Some(settle_at),
        "every stop is sent before the one wait: {log:?}"
    );

    let (world, mut watcher) = node_running_two_accounts();
    world.0.lock().unwrap().stop_outcomes.push_back(HotAccountStop::CoreGone);
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    assert!(
        world.0.lock().unwrap().settled.is_empty(),
        "nothing is settled on a core that is gone"
    );
}

/// The core going away during a stop ends the watcher, like it does during a start.
#[test]
fn the_core_going_away_during_a_stop_ends_the_watcher() {
    let (world, mut watcher) = node_running_two_accounts();
    world.0.lock().unwrap().stop_outcomes.push_back(HotAccountStop::CoreGone);
    world.rows(&alt_deactivated());
    world.change();
    watcher.tick();
    assert!(watcher.done());
}

/// **What a stop is FOR sets its words and its block**, never a rewrite of another stop's words: a lane twin whose row
/// went leads with what to do and keeps its positions, with no block a reader would take for "switched off".
#[test]
fn each_kind_of_stop_has_its_own_words_and_block() {
    // As a person reads the row: under its one id when the node worded it.
    let said = |stop: AccountStop<'_>, open: &[(String, f64)]| {
        let (why, block) = stop.entry_words(open);
        let shown = match &why {
            StopWords::Said(said) => said.rendered(),
            badge => badge.to_string(),
        };
        (shown, block)
    };
    let open = [("BTCUSDT".to_string(), 0.5)];
    let held = "error [tradehub.not_running.position_open]";
    assert_eq!(
        said(AccountStop::Inactive, &open),
        (
            format!("{held}: account inactive; position open at venue: BTCUSDT 0.5"),
            Some(ArmingBlock::AccountInactive)
        )
    );
    assert_eq!(
        said(AccountStop::Inactive, &[]),
        ("account inactive".to_string(), Some(ArmingBlock::AccountInactive)),
        "a block's badge has no id"
    );
    assert_eq!(
        said(AccountStop::Restart(Live), &open),
        (
            format!(
                "{held}: tier changed, restarting at `live`; position open at venue: BTCUSDT 0.5"
            ),
            None
        )
    );
    assert_eq!(
        said(AccountStop::Restart(Live), &[]),
        (
            "error [tradehub.not_running.tier_changed]: tier changed, restarting at `live`"
                .to_string(),
            None
        )
    );
    let why = lane_twin_stopped_why("bybit", Some(Demo), false);
    assert_eq!(why.id().word(), "tradehub.not_running.perp_lane.no_leverage");
    assert_eq!(
        said(AccountStop::TwinGone(&why), &open),
        (format!("{held}: {why}; position open at venue: BTCUSDT 0.5"), None)
    );
}

/// The node's own NOT RUNNING sentences are declared once with an id each (`crate::refusals::RefusalTradehubNotRunning`): the
/// row's reason is the variant's text, its `refusal_id` that id.
#[test]
fn a_not_running_sentence_of_the_nodes_own_has_an_id() {
    let restart = RefusalTradehubNotRunning::RestartRequired;
    assert_eq!(restart.id().word(), "tradehub.not_running.restart_required");
    assert_eq!(
        restart.rendered(),
        "error [tradehub.not_running.restart_required]: restart required to start"
    );
    let open = [("BTCUSDT".to_string(), 0.5)];
    let tier = RefusalTradehubNotRunning::TierChanged { to: Live };
    assert_eq!(
        restart_reason(Live, &open).to_string(),
        format!("{tier}; position open at venue: BTCUSDT 0.5")
    );
}

#[test]
fn the_stop_reason_and_the_open_positions_are_read_off_the_newest_block_of_the_key() {
    assert_eq!(stop_reason(&[]).to_string(), "account inactive");
    assert_eq!(
        stop_reason(&[("BTCUSDT".to_string(), 0.5), ("ETHUSDT".to_string(), -2.0)]).to_string(),
        "account inactive; position open at venue: BTCUSDT 0.5, ETHUSDT -2"
    );
    let position = |symbol: &str, size: f64| vike_execution::PositionView {
        venue: "binance".into(),
        symbol: symbol.into(),
        position_side: vike_model::events::PositionSide::Both,
        size,
        average_price: 100.0,
        unrealized: 0.0,
        mark_source: None,
        leverage: 0.0,
        liquidation_price: 0.0,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        shares: Vec::new(),
        lot: None,
    };
    let block =
        |key: &str, positions: Vec<vike_execution::PositionView>| vike_execution::VenueBlock {
            route_key: vike_execution::testing::account_key(key),
            positions,
            ..Default::default()
        };
    // The account stopped and started again: two blocks under one key, the old one is history.
    let blocks = vec![
        block("binance#ALT", vec![position("BTCUSDT", 1.0)]),
        block("binance", vec![position("BTCUSDT", 9.0)]),
        block("binance#ALT", vec![position("ETHUSDT", 2.0), position("SOLUSDT", 0.0)]),
    ];
    assert_eq!(
        open_positions(&blocks, vike_execution::testing::account_key("binance#ALT")),
        vec![("ETHUSDT".to_string(), 2.0)]
    );
    assert!(open_positions(&blocks, vike_execution::testing::account_key("okx")).is_empty());
}

/// What the stop waits on: the live orders of ONE account in the published snapshot. A terminal order and
/// another account's order (the same exchange, another label) do not count.
#[test]
fn the_stop_waits_on_the_live_orders_of_its_own_account_only() {
    let order = |order_client_id: &str, account: Option<&str>, status: vike_model::OrderStatus| {
        vike_execution::OrderView {
            data_delay: None,
            order_client_id: vike_order_sessions::test_support::key(order_client_id),
            venue: vike_model::Venue::Binance.into(),
            account: account.map(|a| AccountLabel::parse(a).expect("a legal label")),
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(1.0),
            trigger_price: None,
            status,
            venue_order_id: None,
            filled_qty: 0.0,
            average_fill_price: 0.0,
            pending_price: None,
            trail: None,
            limit_offset: None,
            attributes: None,
            trail_percent: None,
            adjust: None,
            release: None,
            display_quantity: None,
            error: None,
            reduce_only: false,
            mount: None,
        }
    };
    use vike_model::OrderStatus::{Accepted, Canceled, Submitted};
    let orders = vec![
        order("a1", Some("ALT"), Accepted),
        order("a2", Some("ALT"), Submitted),
        order("a3", Some("ALT"), Canceled),
        order("d1", None, Accepted),
    ];
    assert_eq!(live_orders_of(&orders, vike_execution::testing::account_key("binance#ALT")), 2);
    assert_eq!(
        live_orders_of(&orders, vike_execution::testing::account_key("binance")),
        1,
        "the default account's own"
    );
    assert_eq!(live_orders_of(&orders, vike_execution::testing::account_key("okx")), 0);
}

/// **A wrapped NOT RUNNING row crosses as a twin that says its words** (protocol 6 carries the twin alone): a row
/// whose account still holds a position and one whose restored holdings nothing manages each have an `error`
/// (`checked_error()` renders them back), so no screen loses "position open at venue" or "NOT managed"; and the
/// watcher's own stop with a position open lists it so.
#[test]
fn a_wrapped_not_running_row_crosses_as_a_twin_that_says_its_words() {
    use crate::refusals::{NotRunningWrapped, RefusalTradehubNotRunning as Row};
    let wrapped = |words: &str| NotRunningWrapped {
        reason: vike_model::NotRunningReason::Arming(vike_model::NotRunningBlock::ACCOUNT_INACTIVE),
        words: words.to_string(),
    };
    for row in [
        Row::PositionOpen { reason: wrapped("account inactive"), held: "BTCUSDT 0.5".to_string() },
        Row::RestoredUnmanaged {
            reason: wrapped("restart required to start"),
            held: "ETHUSDT 2".to_string(),
        },
    ] {
        let code = row.checked_error().unwrap_or_else(|| panic!("{row} crosses as no twin"));
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &code)),
            Some(row.to_string())
        );
    }
    let (why, _) = AccountStop::Inactive.entry_words(&[("BTCUSDT".to_string(), 0.5)]);
    let error = why.error().expect("a position open crosses as its twin");
    assert_eq!(
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &error.code())),
        Some(why.to_string())
    );
}
