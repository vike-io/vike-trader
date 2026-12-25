//! What the watcher starts and leaves alone: the FX open, the hubs, a refusal, the start guards, a gone core.

use super::*;

/// **A Saturday start makes no login and sets ONE timer, at Sunday 21:00 UTC** (owner ruling 2026-11-13). The
/// gatewayhub refused the start (`fx_market_closed`); the account is NOT RUNNING with the words that name the open,
/// is not asked again a second before it (no backoff of retries), and is started once at it, normally.
#[test]
fn an_fx_account_the_closed_market_refused_is_started_once_at_the_open() {
    let world = fxcm_world_at("2026-11-14T12:00:00Z");
    let mut watcher = AccountFollowWatcher::new(world.clone(), Vec::new(), Vec::new());
    world.change();
    world.next_start(fx_closed());
    watcher.tick();
    assert_eq!(world.started(), ["fxcm"]);
    let listed = world.last_published().expect("the refusal is published");
    assert_eq!(listed[0].reason, "FX market closed: login at 2026-11-15T21:00:00Z");
    assert_eq!(listed[0].block, Some(ArmingBlock::FxMarketClosed));
    // The backoff's whole ladder passes, and more: nothing is asked before the open.
    for _ in 0..30 {
        world.advance(Duration::from_secs(3_600));
        watcher.tick();
    }
    world.advance(span("2026-11-15T18:00:00Z", "2026-11-15T20:59:59Z"));
    watcher.tick();
    assert_eq!(world.started(), ["fxcm"], "no start before the open");
    world.advance(Duration::from_secs(1));
    world.next_start(started("fxcm", Demo));
    watcher.tick();
    assert_eq!(world.started(), ["fxcm", "fxcm"], "the open starts it, once");
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("fxcm")));
    assert!(world.last_published().expect("published").is_empty(), "it runs now");
}

/// **A box that runs nothing without its hubs**: a box whose every running account is `demo`/`live` runs nothing
/// without the gatewayhub (`Some`), and without the datahub too when every one is on a mounted venue (`Some(true)`);
/// one `paper` account, or no account at all, runs something (`None`). A row the tier authority does not run (two
/// active tiers) counts for neither.
#[test]
fn a_box_that_runs_nothing_without_the_hubs_is_named_and_any_paper_account_is_not() {
    let mounted = ["bybit".to_string(), "binance".to_string()];
    let crypto =
        || {
            AdapterPolicy::default()
                .with_account("bybit", &AccountLabel::Default, Demo)
                .with_account("binance", &AccountLabel::Default, Live)
        };
    assert_eq!(nothing_runs_without_the_hubs(&crypto().accounts, &mounted), Some(true));
    let unmounted = crypto().with_account("okx", &AccountLabel::Default, Demo).accounts;
    assert_eq!(
        nothing_runs_without_the_hubs(&unmounted, &mounted),
        Some(false),
        "an account on an unmounted venue runs without the datahub's prices: the gatewayhub alone"
    );
    let paper = crypto().with_account("okx", &AccountLabel::Default, Paper).accounts;
    assert_eq!(nothing_runs_without_the_hubs(&paper, &mounted), None, "paper runs");
    assert_eq!(
        nothing_runs_without_the_hubs(&AdapterPolicy::default().accounts, &mounted),
        None,
        "no account at all keeps today's answer"
    );
    let conflict = crypto()
        .with_account("okx", &AccountLabel::Default, Demo)
        .with_account("okx", &AccountLabel::Default, Live)
        .accounts;
    assert_eq!(
        nothing_runs_without_the_hubs(&conflict, &mounted),
        Some(true),
        "two active tiers run nothing, so the unmounted okx counts for neither answer"
    );
}

/// **An FX account the BOOT met closed is seeded the same way**: one start, at the open.
#[test]
fn an_fx_account_the_boot_met_closed_is_started_at_the_open() {
    let world = fxcm_world_at("2026-11-13T22:30:00Z");
    let booted = vec![ArmingNotRunningView {
        account: AccountNamed::of("fxcm", AccountLabel::Default),
        tier: Some(Demo),
        reason: "FX market closed: login at 2026-11-15T21:00:00Z".to_string(),
        block: Some(ArmingBlock::FxMarketClosed),
        refusal_id: None,
    }];
    let mut watcher = AccountFollowWatcher::new(world.clone(), Vec::new(), booted);
    world.advance(span("2026-11-13T22:30:00Z", "2026-11-15T20:59:00Z"));
    watcher.tick();
    assert!(world.started().is_empty(), "nothing before the open");
    world.advance(Duration::from_secs(60));
    world.next_start(started("fxcm", Demo));
    watcher.tick();
    assert_eq!(world.started(), ["fxcm"]);
}
#[test]
fn wanted_accounts_resolve_through_the_one_tier_authority() {
    let policy = AdapterPolicy::default()
        .with_account("binance", &AccountLabel::Default, Demo)
        .with_account("bybit", &AccountLabel::Default, Live)
        .with_account("okx", &AccountLabel::Default, Paper);
    let wanted = wanted_accounts(&policy.accounts);
    let tier_of = |key: &str| wanted.iter().find(|w| w.route_key.word() == key).map(|w| w.tier);
    assert_eq!(tier_of("binance"), Some(Ok(Demo)));
    assert_eq!(tier_of("bybit"), Some(Ok(Live)));
    assert_eq!(tier_of("okx"), Some(Ok(Paper)));
    assert_eq!(
        tier_of("deribit"),
        Some(Err(ArmingBlock::NoAccountRow)),
        "every venue lists its default account, and no row means it does not run"
    );
}

#[test]
fn a_store_that_did_not_change_starts_nothing() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    watcher.tick();
    watcher.tick();
    assert!(world.started().is_empty());
    assert_eq!(world.publications(), 0);
}

#[test]
fn an_active_account_without_an_engine_is_started_and_the_rest_are_left_alone() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    let before = vec![ArmingNotRunningView {
        account: AccountNamed::of("binance", alt()),
        tier: Some(Demo),
        reason: "account inactive".to_string(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }];
    watcher.not_running = before;
    world.change();
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    // Only the account with no engine is asked; the default account that runs is not touched.
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
    assert_eq!(world.last_published(), Some(Vec::new()), "the started account leaves the list");
    // A later change that moves nothing about it starts nothing again.
    world.change();
    watcher.tick();
    assert_eq!(world.started().len(), 1, "an account that runs is never started twice");
}

#[test]
fn a_refusal_is_that_one_account_not_running_and_is_tried_again_on_its_backoff() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.change();
    world.next_start(not_running(ArmingBlock::GatewayUnavailable));
    watcher.tick();
    let listed = world.last_published().expect("the refusal is published");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].route_key(), "binance#ALT");
    assert_eq!(listed[0].reason, ArmingBlock::GatewayUnavailable.as_str());
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
    assert!(
        watcher.running.contains_key(&vike_execution::testing::account_key("binance")),
        "the account that runs keeps running"
    );

    // The same refusal again does not republish an identical list ...
    world.advance(MAX_POLL);
    world.next_start(not_running(ArmingBlock::GatewayUnavailable));
    watcher.tick();
    assert_eq!(world.started().len(), 2, "tried again when its pause ran out");
    assert_eq!(world.publications(), 1, "an unchanged list is not published twice");

    // ... and when the gatewayhub is back the account starts and leaves the list.
    world.advance(MAX_POLL);
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.last_published(), Some(Vec::new()));
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#ALT")));
}

#[test]
fn a_tier_the_build_does_not_follow_is_listed_as_needing_a_restart() {
    let world = Scripted::default();
    world.rows(&AdapterPolicy::default().with_account("binance", &alt(), Paper));
    let mut watcher = AccountFollowWatcher::new(world.clone(), Vec::new(), Vec::new());
    world.change();
    world.next_start(HotAccountStart::RestartRequired(
        "this venue's price feed was not wired at boot".into(),
    ));
    watcher.tick();
    let listed = world.last_published().expect("published");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].route_key(), "binance#ALT");
    assert_eq!(listed[0].reason, "restart required to start");
    assert_eq!(
        crate::test_support::kept_word(listed[0].refusal_id.as_ref()),
        Some("tradehub.not_running.restart_required")
    );
    assert!(watcher.running.is_empty(), "nothing was started");
    // A restart is nothing a backoff mends: the clock asks nothing again.
    world.advance(MAX_POLL * 4);
    watcher.tick();
    assert_eq!(world.started().len(), 1);
}

/// **A `live` Hyperliquid account is not hot-started beside a feed wired for the TEST network** (the node
/// booted with a `demo` account only, then `hyperliquid#LIVE` is activated): it would be priced and
/// ceiling-checked off the test book. It is NOT RUNNING with a restart text that names the reason, and the
/// control door (which refuses an account that is not running) keeps refusing its foreign coins. The other
/// cells start as they always did: a `demo` account beside the main-network feed (mainnet wins), a `live`
/// one beside it, a `demo` one beside the test-network feed, other venues, a box with no Hyperliquid feed.
#[test]
fn a_live_hyperliquid_account_is_not_started_beside_a_test_network_feed() {
    use vike_model::VenueNetwork::{Mainnet, Testnet};
    let why = hyperliquid_feed_refusal("hyperliquid", Ok(Live), Some(Testnet))
        .expect("a live account beside a test-network feed waits for the restart");
    assert!(why.contains("TEST network") && why.contains("next restart"), "{why}");
    assert_eq!(
        why,
        "Hyperliquid's price feed was wired for the TEST network when this tradehub \
         started, and a `live` account trades on the main network, so it would be priced off \
         the wrong book. A strategy mounted on Hyperliquid reads that feed, so it is not \
         re-dialled under it: the account starts with the next restart of this tradehub (batch \
         every account change into that one restart)",
        "the restart text, never an arming word"
    );
    for (venue, tier, feed) in [
        ("hyperliquid", Ok(Demo), Some(Testnet)),
        ("hyperliquid", Ok(Demo), Some(Mainnet)),
        ("hyperliquid", Ok(Live), Some(Mainnet)),
        ("hyperliquid", Ok(Live), None),
        ("hyperliquid", Ok(Paper), Some(Testnet)),
        ("hyperliquid", Err(ArmingBlock::AdapterFailed), Some(Testnet)),
    ] {
        assert_eq!(hyperliquid_feed_refusal(venue, tier, feed), None, "{venue} {tier:?} {feed:?}");
    }
    // No other venue's account waits for that restart: every other roster venue, and a word that names none.
    for venue in
        vike_model::VENUES.iter().copied().filter(|v| *v != "hyperliquid").chain(["no-such-venue"])
    {
        assert_eq!(hyperliquid_feed_refusal(venue, Ok(Live), Some(Testnet)), None, "{venue}");
    }
}

/// The rows of a Hyperliquid ALT account at `tier`, holding its key (so the account arms at that tier).
fn hyperliquid_alt(tier: vike_model::AccountTier) -> AccountDirectory {
    AdapterPolicy::default()
        .with_account("hyperliquid", &alt(), tier)
        .with_credentials("hyperliquid", &alt(), tier, &[("PRIVATE_KEY", "not-a-real-key")])
        .accounts
}

/// The start guards over feed guards of a start that held back `waiting`, left `capped` unwired for good, and wired
/// Hyperliquid on `feed` (`movable`: as its price-only feed).
fn start_guards(
    waiting: &[&str],
    capped: &[&str],
    feed: Option<vike_model::VenueNetwork>,
    movable: bool,
) -> StartGuards {
    let set = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect();
    StartGuards {
        feeds: Arc::new(crate::late_feeds::FeedGuards::new(
            set(waiting),
            set(capped),
            feed,
            movable,
        )),
    }
}

/// **`AccountFollowWorldLive::start` runs the feed guards, and they refuse what they should.** `AccountFollowWorldLive` needs a core
/// (`HotAccounts` is built only by the assembly), so the decision lives in `StartGuards::refusal`, which
/// `start` calls before it builds a backend, and `AccountFollowParts::feeds` reaches it in `spawn`. Both
/// joins are pinned on the source below. Mutations: deleting the `self.guards.refusal(..)` call in `start`
/// (or moving it after the backend) fails the source pin; handing `StartGuards` fresh guards in `spawn` fails the
/// other; weakening `hyperliquid_feed_refusal` or `refusal` fails the behaviour half.
#[test]
fn the_start_guards_refuse_a_live_hyperliquid_account_beside_a_testnet_feed() {
    use vike_model::VenueNetwork::{Mainnet, Testnet};
    let guards = |feed| start_guards(&[], &[], feed, false);
    let live = hyperliquid_alt(Live);
    let demo = hyperliquid_alt(Demo);

    let refused = guards(Some(Testnet)).refusal(&live, "hyperliquid", &alt());
    assert!(
        matches!(&refused, Some(HotAccountStart::RestartRequired(why)) if why.contains("TEST network")),
        "{refused:?}"
    );
    // The controls start as before: demo on the test network, live and demo on the main network, and a
    // box with no Hyperliquid feed (the account is then not priced at all, which the door refuses).
    for (rows, feed) in
        [(&demo, Some(Testnet)), (&live, Some(Mainnet)), (&demo, Some(Mainnet)), (&live, None)]
    {
        let verdict = guards(feed).refusal(rows, "hyperliquid", &alt());
        assert!(verdict.is_none(), "{feed:?}: {verdict:?}");
    }
    // A feed that does not join keeps the restart.
    let capped = start_guards(&[], &["binance"], None, false);
    assert!(matches!(
        capped.refusal(&AccountDirectory::default(), "binance", &alt()),
        Some(HotAccountStart::RestartRequired(_))
    ));

    // The joins, on the whitespace-free source.
    let src: String = include_str!("../account_follow.rs").split_whitespace().collect();
    let live_world = &src[src
        .find("implAccountFollowWorldforAccountFollowWorldLive")
        .expect("the production World")..];
    let start =
        &live_world[live_world.find("fnstart(&mutself,").expect("AccountFollowWorldLive::start")..];
    let start = &start[..start.find("fnpublish_not_running").expect("the next method")];
    let guard =
        start.find("self.guards.refusal(accounts,venue,label)").expect("start runs the guards");
    let backend = start.find("fresh(accounts.clone()").expect("start builds a backend");
    assert!(guard < backend, "the guards run before any backend is built");
    assert!(
        src.contains("guards:StartGuards{feeds},"),
        "spawn hands the guards the start's own feed guards, not fresh ones"
    );
}

/// **A venue whose feed WAITS is a transient refusal, and the account starts once the feed has joined** (decision
/// 0314): `price feeds unavailable` while the late feeds have not wired it (the watcher asks again on its backoff,
/// `is_transient`), nothing once they have. A `live` Hyperliquid account beside the PRICE-ONLY feed on the test network
/// waits the same way and asks the late feeds to move that feed to the main network; beside a MOUNT's feed it keeps the
/// restart. Mutations: answering a waiting venue `restart required`, or not asking for the move, fails here.
#[test]
fn a_waiting_feed_holds_the_start_until_it_joins_and_a_live_hyperliquid_start_asks_for_the_main_network()
 {
    use vike_model::VenueNetwork::{Mainnet, Testnet};
    let waits = |verdict: &Option<HotAccountStart>| {
        matches!(verdict, Some(HotAccountStart::NotRunning(nr))
            if nr.block == ArmingBlock::FeedsUnavailable && nr.venue == "binance")
    };
    let binance = AdapterPolicy::default().with_account("binance", &alt(), Demo).accounts;
    let guards = start_guards(&["binance"], &[], None, false);
    let verdict = guards.refusal(&binance, "binance", &alt());
    assert!(waits(&verdict), "{verdict:?}");
    assert!(is_transient(ArmingBlock::FeedsUnavailable, None), "asked again on the backoff");
    // Another venue is not held by binance's wait.
    assert!(guards.refusal(&AccountDirectory::default(), "bybit", &alt()).is_none());

    // The price-only Hyperliquid feed on the TEST network: a `live` start waits and asks for the move...
    let live = hyperliquid_alt(Live);
    let movable = start_guards(&[], &[], Some(Testnet), true);
    let verdict = movable.refusal(&live, "hyperliquid", &alt());
    assert!(
        matches!(&verdict, Some(HotAccountStart::NotRunning(nr)) if nr.block == ArmingBlock::FeedsUnavailable),
        "{verdict:?}"
    );
    assert!(movable.feeds.take_hl_mainnet_ask(), "the late feeds are asked to move it");
    // ...and starts once it dials the main network.
    let moved = start_guards(&[], &[], Some(Mainnet), true);
    assert!(moved.refusal(&live, "hyperliquid", &alt()).is_none());
    assert!(!moved.feeds.take_hl_mainnet_ask(), "nothing is asked of a feed already moved");
}

#[test]
fn a_store_that_cannot_be_read_changes_nothing_that_runs() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.0.lock().unwrap().changes.push_back(Err("database is locked".to_string()));
    watcher.tick();
    assert!(world.started().is_empty(), "an unreadable store is not an answer");
    assert_eq!(world.publications(), 0);
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance")));
    // ... and the next poll that can read acts on the rows as usual.
    world.change();
    world.next_start(started("binance#ALT", Demo));
    watcher.tick();
    assert_eq!(world.started(), vec!["binance#ALT".to_string()]);
}

#[test]
fn a_running_account_whose_row_stopped_saying_so_keeps_running() {
    // A table with NO row for it is not a deactivation (slice S2 stops on `account inactive` only): the
    // engine stays, nothing is started or published, and the difference is reported.
    let world = Scripted::default();
    world.rows(&AdapterPolicy::default().with_account("binance", &AccountLabel::Default, Demo));
    let mut watcher = AccountFollowWatcher::new(
        world.clone(),
        vec![vike_execution::testing::account_key("binance")],
        Vec::new(),
    );
    world.rows(&AdapterPolicy::default());
    world.change();
    watcher.tick();
    assert!(world.started().is_empty());
    assert_eq!(world.publications(), 0);
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance")),
        Some(&Some(Demo)),
        "it still runs, at the tier it started at"
    );
}

#[test]
fn the_core_going_away_ends_the_watcher() {
    let (world, mut watcher) = node_with_a_second_demo_account();
    world.change();
    world.next_start(HotAccountStart::CoreGone);
    watcher.tick();
    assert!(watcher.done());
}
