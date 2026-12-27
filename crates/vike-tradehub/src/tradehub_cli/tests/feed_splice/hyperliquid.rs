//! The hyperliquid splice: a scripted print through the REAL arm reaches the mounted strategy's `on_tick_trade`, as a
//! tick backtest over the same coin hands it every recorded trade.

use super::*;
use std::time::Duration;
use vike_log::poll::wait_until;
use vike_marketdata::TickTrade;
use vike_model::Venue;

/// The label every scripted lane stamps: the venue's own slug, which is what the core dispatches on.
const VENUE: &str = "hyperliquid";

/// The test's [`StrategyLaneFactories`] impl: `client` hands the arm the scripted double (trades served) on the network
/// the plan named.
struct ScriptedCtors {
    subs: Arc<Mutex<Vec<(&'static str, String)>>>,
}

impl StrategyLaneFactories for ScriptedCtors {
    crate::testutil::scripted_strategy!();

    fn client(
        &self,
        venue: &str,
        network: Option<&str>,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        // The PRICE-ONLY dials wired beside a mount's feed are not what this test scripts.
        if venue != VENUE {
            return Err(format!("{venue}: this scripted constructor serves hyperliquid only"));
        }
        assert_eq!(network, Some("testnet"), "an unarmed hyperliquid plan dials the test network");
        Ok(Box::new(ScriptedFeed::new(VENUE, true, sink, Arc::clone(&self.subs))))
    }
}

/// A mount that only listens: every print its `on_tick_trade` hears.
struct HearsPrints(Arc<Mutex<Vec<TickTrade>>>);

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for HearsPrints {
    fn on_tick_trade(&mut self, _broker: &mut vike_core::LiveBroker, t: &TickTrade) {
        self.0.lock().expect("prints").push(t.clone());
    }
}

/// **A live hyperliquid mount hears the venue's trade prints**: the REAL `wire_venue_feeds` hyperliquid arm subscribes
/// the mount's trade lane beside its bars and quotes, and the print the scripted lane emits crosses sink → core tick lane
/// → the mount's own `(hyperliquid, symbol)` key → `on_tick_trade`, fields unchanged. Red against the arm as it was
/// (bars + quotes): nothing subscribed the trade lane, so the scripted print never left the double and the wait timed
/// out, while a tick backtest of the same coin fired the hook on every recorded trade.
#[test]
fn a_scripted_hyperliquid_print_reaches_the_mounts_on_tick_trade_through_the_arms_own_wiring() {
    let symbol =
        super::fixture_account_symbol(VENUE).expect("a hyperliquid account states a symbol");
    let config = MountPlacement::new(Venue::Hyperliquid, symbol, 100_000.0, 1.0);
    let plan = venue_feed_plan(
        &config,
        &vike_tradehub_core::ArmingTable::default(),
        &vike_tradehub_core::AdapterPolicy::default(),
    )
    .expect("keyless hyperliquid plans over an unarmed table");

    let prints: Arc<Mutex<Vec<TickTrade>>> = Arc::default();
    let strategy: Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send> =
        Box::new(HearsPrints(Arc::clone(&prints)));
    let mount = build_paper_multi_strategy_core_with(
        vec![MountBuild { strategy: strategy.into(), spec: config.clone() }],
        StrategyCorePaperConfig::default(),
    );

    let subs: Arc<Mutex<Vec<(&'static str, String)>>> = Arc::default();
    let ctors = ScriptedCtors { subs: Arc::clone(&subs) };
    let wrap = |sink: Arc<dyn DataClientSink>| sink;
    let mut feeds = wire_venue_feeds(
        &plan,
        &[&config],
        &mount.handle,
        &HashSet::new(),
        &[],
        &[vike_model::accounts::account_keys::AccountLabel::Default],
        &HashSet::new(),
        &wrap,
        &ctors,
    )
    .expect("the hyperliquid arm subscribes a scripted feed without error");

    // THE SPLICE first: the behavioural half is the one that fails on an arm without its trade lane.
    assert!(
        wait_until(Duration::from_secs(10), || !prints.lock().expect("prints").is_empty()),
        "no print reached the mount's on_tick_trade within 10s (subscriptions the arm made: {:?})",
        subs.lock().expect("subs")
    );
    let heard = prints.lock().expect("prints")[0].clone();
    let sent = scripted_print(Symbol::new(symbol));
    assert_eq!(
        (heard.timestamp, heard.price, heard.size, heard.is_buyer_maker, heard.symbol.as_str()),
        (sent.timestamp, sent.price, sent.size, sent.is_buyer_maker, sent.symbol.as_str()),
        "the print reaches the hook as the lane delivered it"
    );

    // The LABEL half: the mount's own key, once per verb, and no book (the venue serves none).
    let expect: Vec<(&'static str, String)> = vec![
        ("bars", format!("{symbol}@1m")),
        ("quotes", symbol.to_string()),
        ("trades", symbol.to_string()),
    ];
    assert_eq!(
        *subs.lock().expect("subs"),
        expect,
        "the arm's subscription set IS the mount's own key"
    );

    feeds.shutdown();
    mount.handle.shutdown_and_join();
}

/// The boot's own mount on the coin: it listens to nothing, and no boot lane is opened for it here.
struct Quiet;

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for Quiet {}

/// **A mount added while the node runs hears the venue's trade prints, as a boot mount does** (#3900's runtime half):
/// the mount is handed to the RUNNING core (`AccountChange::AddMounts`, the door every mount added after the boot comes
/// through), and its tick lane is opened the way the lane keeper holds a runtime mount's
/// (`TradeLeaseRegistry::open_hold`: the venue feed's watcher), on the price-only dial a box with no hyperliquid boot
/// mount wires. The watcher opens the lanes the boot arm opens (`crate::feeds::TickLane::of`), so the scripted print
/// reaches the runtime mount's `on_tick_trade`. Red against the watcher as it was: it opened the quote lane alone, the
/// print never left the double, and the wait timed out.
#[test]
fn a_runtime_mount_hears_the_trade_prints_a_boot_mount_hears() {
    let symbol =
        super::fixture_account_symbol(VENUE).expect("a hyperliquid account states a symbol");
    let boot = MountPlacement::new(Venue::Hyperliquid, symbol, 100_000.0, 1.0);
    let quiet: Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send> =
        Box::new(Quiet);
    let core = build_paper_multi_strategy_core_with(
        vec![MountBuild { strategy: quiet.into(), spec: boot.clone() }],
        StrategyCorePaperConfig::default(),
    );
    let subs: Arc<Mutex<Vec<(&'static str, String)>>> = Arc::default();
    let ctors = ScriptedCtors { subs: Arc::clone(&subs) };
    let wrap = |sink: Arc<dyn DataClientSink>| sink;
    let mut feed = crate::feeds::wire_hl_price_feed(
        &vike_model::VenueNetwork::Testnet,
        &core.handle,
        &wrap,
        &ctors,
    )
    .expect("the price-only dial");
    assert!(subs.lock().expect("subs").is_empty(), "the price-only dial opens no lane by itself");

    // The mount added at runtime, on the coin the engine was started on (its id is its controller id, which is a
    // plain filename segment).
    const RUNTIME: &str = "runtime_prints";
    let prints: Arc<Mutex<Vec<TickTrade>>> = Arc::default();
    let strategy: Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send> =
        Box::new(HearsPrints(Arc::clone(&prints)));
    let spec = MountPlacement { controller_id: Some(RUNTIME.to_string()), ..boot };
    core.handle
        .event_sender()
        .add_account_mounts(Box::new(vec![
            MountBuild { strategy: strategy.into(), spec }.into_mount(),
        ]))
        .expect("the core runs");
    let cell = core.handle.snapshot_cell();
    assert!(
        wait_until(Duration::from_secs(10), || {
            cell.load().mounts.iter().any(|m| m.mount_id.name() == RUNTIME)
        }),
        "the core never held the runtime mount"
    );
    // …and its tick lane, held as the lane keeper holds it.
    let watcher = feed.price_watcher().expect("the hyperliquid feed has a watcher");
    watcher.subscribe_ticks(symbol).expect("the runtime mount's lane opens");

    assert!(
        wait_until(Duration::from_secs(10), || !prints.lock().expect("prints").is_empty()),
        "no print reached the runtime mount's on_tick_trade within 10s (lanes opened: {:?})",
        subs.lock().expect("subs")
    );
    assert_eq!(
        *subs.lock().expect("subs"),
        vec![("quotes", symbol.to_string()), ("trades", symbol.to_string())],
        "the runtime mount's lanes are the boot arm's per-symbol lanes"
    );

    feed.shutdown();
    core.handle.shutdown_and_join();
}
