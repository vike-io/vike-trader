//! **One refusal per family through the REAL hops** (wave 2, W12b): the venue's own refusal, raised inside
//! the gatewayhub's real venue client, crosses the real gatewayhub server, the real datahub strategy lane
//! and the tradehub's real `DataClientStrategyLane`, and comes out of the REAL feed arm as the text an operator reads.
//!
//! # What is real, and what is scripted
//!
//! * the gatewayhub is `vike_gatewayhub::server::accept::serve` over the PRODUCTION data lane
//!   (`DataLaneBridge::new(..).with_credentialed(..)`): the real oanda, IG and deribit clients are built by the
//!   real tables and refuse an interval BEFORE any network (their `subscribe_bars` checks the interval
//!   first), so no venue socket is ever dialled;
//! * the datahub is `serve_with_lanes` over a real `StrategyLane` and the real `FeedBroker` with
//!   `real_client_table` (the gatewayhub client the daemon builds), under a `Scope::Trade` key;
//! * the tradehub side is `StrategyLaneFactoriesProduction` + `wire_venue_feeds`, the production constructor and the arm;
//! * scripted: the credential store (an `AccountSource` holding fake demo credentials, never a real
//!   store or key) and the paper core the arm wires its sinks onto.
//!
//! It replaces what the plans used to pin before the bridge tables left the tradehub
//! (`oanda_plan_refuses_..._an_unservable_interval`, `ig_plan_refuses_..._an_unstreamable_interval`,
//! `deribit_plan_refuses_..._an_unservable_interval`): the refusal still happens, one hop further, and
//! this is the test that says what the operator reads.

use std::collections::HashSet;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use vike_model::Venue;

use vike_data::{DataClientSink, HistoryStore, HistoryStoreMemory};
use vike_datahub::feeds::FeedBroker;
use vike_datahub::feeds::venues::{real_client_table, sharing_for, strategy_venues};
use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
use vike_datahub::strat::{StrategyLane, StrategyLaneLimits};
use vike_gatewayhub::data::accounts::AccountSource;
use vike_gatewayhub::data::credentialed::CredentialedStreamLane;
use vike_gatewayhub::data::venues::DataLaneBridge;
use vike_gatewayhub::server::accept::serve;
use vike_gatewayhub::server::bind::bind_loopback;
use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub::testkit::gateway::keys;
use vike_gatewayhub::testkit::rest::RestLaneScript;
use vike_gatewayhub_client::client::GatewayLink;
use vike_hub_protocol::auth::HubKeys;
use vike_model::AccountTier;
use vike_secrets::account_credentials::CredentialRegistry;
use vike_secrets::account_directory::AccountDirectory;
use vike_secrets::{AccountRow, AccountRows};
use vike_tradehub::feeds::{
    FeedRefusal, FeedRefusalClass, StrategyLaneFactories, StrategyLaneFactoriesProduction,
    venue_feed_plan, wire_venue_feeds,
};
use vike_tradehub_core::{
    MountBuild, MountPlacement, StrategyCorePaperConfig, StrategyCorePaperHalt,
    build_paper_multi_strategy_core_with,
};

const TRADE_KEY: &[u8] = b"refusal-chain-strategy-lane-key";

/// Where the down gatewayhub "is": a privileged port no test can listen at, so a dial is refused at once, every time
/// ([`Stack::start_without_gatewayhub`]).
const NO_GATEWAYHUB: &str = "127.0.0.1:1";

/// Fake demo credentials for the credentialed venues, on the default accounts' rows (ids 1, 2, 3).
struct FakeAccounts(AccountDirectory);

impl AccountSource for FakeAccounts {
    fn directory(&self, _venue: &str) -> AccountDirectory {
        self.0.clone()
    }
}

fn account(id: i64, venue: &str) -> AccountRow {
    AccountRow {
        id,
        venue: venue.to_string(),
        tier: AccountTier::Demo,
        label: None,
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    }
}

fn fake_accounts() -> Arc<dyn AccountSource> {
    let mut book = CredentialRegistry::new();
    for (field, value) in [("CLIENT_ID", "fake"), ("CLIENT_SECRET", "fake"), ("ACCOUNT_ID", "fake")]
    {
        book.insert_account(1, field, value);
    }
    for (field, value) in [("API_KEY", "fake-ig-key"), ("IDENTIFIER", "fake"), ("PASSWORD", "fake")]
    {
        book.insert_account(2, field, value);
    }
    for (field, value) in [("API_KEY", "fake-oanda-token"), ("ACCOUNT_ID", "101-004-0000000-001")] {
        book.insert_account(3, field, value);
    }
    let rows = vec![account(1, "alpaca"), account(2, "ig"), account(3, "oanda")];
    Arc::new(FakeAccounts(
        AccountDirectory::from_rows(AccountRows::Known(rows), None).with_credentials(book),
    ))
}

/// The whole stack under the tradehub: a gatewayhub over the production lane and a datahub over it.
struct Stack {
    datahub: String,
    stop: Arc<AtomicBool>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Stack {
    fn start() -> Self {
        Self::start_with(true)
    }

    /// The datahub UP over a gatewayhub that is NOT there (its address is a port nothing listens at): the mixed
    /// outage the feed gate's probe cannot see, because it asks the datahub only.
    ///
    /// ⚠ The port is [`NO_GATEWAYHUB`], never a freed ephemeral one: the sibling tests of this file run at the same
    /// time, each binding a gatewayhub at `127.0.0.1:0` with the same test keys, and one that took the freed port
    /// answered this datahub's dial, took its subscribe and then stopped with its own test (#3650's CI: "the link was
    /// lost before the subscription was acknowledged").
    fn start_without_gatewayhub() -> Self {
        Self::start_with(false)
    }

    fn start_with(gateway_up: bool) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();

        // The gatewayhub: the production data lane, credentialed streams included, over the release's
        // addresses (a box with no store reads the seed's `venue_url` rows, decision 0265).
        let settings = vike_secrets::venue_setting::seeded_venue_settings();
        let lane = DataLaneBridge::new(settings.clone())
            .with_credentialed(CredentialedStreamLane::new(fake_accounts(), None, &settings, None));
        let lanes = vike_gatewayhub::server::lanes::ServerLanes {
            data: Arc::new(lane),
            rest: Arc::new(RestLaneScript::new()),
        };
        let flag = Arc::clone(&stop);
        let gateway = if gateway_up {
            let listener = bind_loopback("127.0.0.1:0").expect("bind the gatewayhub");
            let gateway = listener.local_addr().expect("addr").to_string();
            threads.push(
                std::thread::Builder::new()
                    .name("chain-gatewayhub".into())
                    .spawn(move || {
                        let _ = serve(listener, keys(), lanes, ServerConfig::PRODUCTION, flag);
                    })
                    .expect("spawn the gatewayhub"),
            );
            gateway
        } else {
            drop((lanes, flag));
            NO_GATEWAYHUB.to_string()
        };

        // The datahub: the strategy lane over the broker the daemon builds (`real_client_table`).
        let link = GatewayLink::new(gateway, keys());
        let broker = FeedBroker::new(real_client_table(&link), sharing_for);
        let hub = StrategyLane::new(
            broker,
            strategy_venues().into_iter().map(str::to_string).collect(),
            None,
            StrategyLaneLimits::PRODUCTION,
        );
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the datahub");
        let datahub = listener.local_addr().expect("addr").to_string();
        let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
        let hub_keys = HubKeys::new(b"chain-observe".to_vec(), b"chain-control".to_vec())
            .with_trade(TRADE_KEY.to_vec());
        let lanes = ServerLanes { strat: Some(hub), ..ServerLanes::default() };
        threads.push(
            std::thread::Builder::new()
                .name("chain-datahub".into())
                .spawn(move || {
                    let _ = serve_with_lanes(
                        listener,
                        store,
                        None,
                        Some(hub_keys),
                        None,
                        None,
                        lanes,
                        None,
                        ServerTimings::PRODUCTION,
                    );
                })
                .expect("spawn the datahub"),
        );
        Self { datahub, stop, threads: Mutex::new(threads) }
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        // The gatewayhub's accept loop ends on the flag; the datahub's server is detached (it lives for
        // the test process), as in every other rig of this kind.
        self.stop.store(true, Ordering::SeqCst);
        let threads = std::mem::take(&mut *self.threads.lock().expect("threads"));
        drop(threads);
    }
}

/// The mount config of `venue` on its wired market, at `interval`.
fn config(venue: Venue, symbol: &str, tick_size: f64, interval: &str) -> MountPlacement {
    let mut config = MountPlacement::new(venue, symbol, 100_000.0, tick_size);
    config.interval = vike_marketdata::test_support::bar_interval(interval);
    config
}

/// Run the REAL arm for `config` over the stack and return the refusal: the class the start decides on and the text
/// the operator reads.
fn refusal_of(stack: &Stack, config: &MountPlacement) -> FeedRefusal {
    let plan = venue_feed_plan(
        config,
        &vike_tradehub_core::ArmingTable::default(),
        &vike_tradehub_core::AdapterPolicy::default(),
    )
    .unwrap_or_else(|e| {
        panic!(
            "{}: the plan passes this interval (the bridge's table is not its to read): {e}",
            config.venue
        )
    });
    let sentinel = std::env::temp_dir()
        .join(format!("vike-refusal-chain-{}-{}", config.venue, std::process::id()))
        .join("HALT");
    let strategy: Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send> =
        Box::new(vike_strategy_lab::takers::buy_hold::BuyHold::new(0.001, None));
    let mount = build_paper_multi_strategy_core_with(
        vec![MountBuild { strategy: strategy.into(), spec: config.clone() }],
        StrategyCorePaperConfig {
            halt: StrategyCorePaperHalt::Pinned(sentinel),
            ..Default::default()
        },
    );
    let ctors =
        StrategyLaneFactoriesProduction::new(stack.datahub.clone(), Some(TRADE_KEY.to_vec()));
    let wrap = |sink: Arc<dyn DataClientSink>| sink;
    let outcome = wire_venue_feeds(
        &plan,
        &[config],
        &mount.handle,
        &HashSet::new(),
        &[],
        &[vike_model::accounts::account_keys::AccountLabel::Default],
        &HashSet::new(),
        &wrap,
        &ctors,
    );
    mount.handle.shutdown_and_join();
    match outcome {
        Ok(_) => panic!("{}: a refused interval must refuse the mount", config.venue),
        Err(e) => e,
    }
}

/// **OANDA, an interval its candle table has no granularity for**: the real oanda client refuses `7m` at the
/// gatewayhub before any socket, and the words survive three hops and the arm.
#[test]
fn an_oanda_interval_the_bridge_cannot_serve_is_refused_with_the_bridges_words() {
    let stack = Stack::start();
    let err = refusal_of(&stack, &config(Venue::Oanda, "EURUSD", 0.00001, "7m")).text;
    println!("oanda 7m, as the operator reads it: {err}");
    assert!(err.contains("no OANDA candle granularity"), "{err}");
    assert!(err.contains("EURUSD") && err.contains("7m"), "{err}");
}

/// **IG, an interval Lightstreamer has no scale for.**
#[test]
fn an_ig_interval_the_bridge_cannot_stream_is_refused_with_the_bridges_words() {
    let stack = Stack::start();
    let err = refusal_of(&stack, &config(Venue::Ig, "CS.D.EURUSD.MINI.IP", 0.1, "15m")).text;
    println!("ig 15m, as the operator reads it: {err}");
    assert!(err.contains("ig streams no 15m candles"), "{err}");
}

/// **Deribit, an interval its `chart.trades` resolution table has no code for** (nothing above `2h`: the venue
/// cuts its daily bar from 08:00 UTC, its settlement hour): refused at the gatewayhub by the deribit client's own
/// `subscribe_bars` (`refuse_bars_interval`), in words that name why and the way out.
#[test]
fn a_deribit_interval_with_no_resolution_code_is_refused_with_the_bridges_words() {
    let stack = Stack::start();
    let err = refusal_of(&stack, &config(Venue::Deribit, "BTC-PERPETUAL", 0.5, "1d")).text;
    println!("deribit 1d, as the operator reads it: {err}");
    assert!(err.contains("BTC-PERPETUAL@1d") && err.contains("08:00 UTC"), "{err}");
    assert!(err.contains("Take 1h") && err.contains("run.timeframes"), "{err}");
}

/// **ALPACA keeps its rule where it always was, at the PLAN** (a string rule, not a bridge table: 1m bars
/// only). Polymarket's same-token and ctrader's same-venue interval gates are unit tests
/// (`feed_splice/feed_outage.rs`, `alpaca_ctrader.rs`): they run before any core spawns.
#[test]
fn alpacas_one_minute_rule_stays_at_the_plan() {
    let alpaca = config(Venue::Alpaca, "AAPL", 0.01, "5m");
    let err = venue_feed_plan(
        &alpaca,
        &vike_tradehub_core::ArmingTable::default(),
        &vike_tradehub_core::AdapterPolicy::default(),
    )
    .expect_err("alpaca serves 1m bars only");
    assert!(err.contains("1m"), "{err}");
}

/// **Datahub UP, gatewayhub DOWN: the first subscribe is refused NOT NOW, by its CLASS, and the start can survive it
/// where nothing live runs** (review 17, finding 1, scenario A; D17). The feed gate's probe asks the datahub only and
/// passes; the refusal comes from the datahub's own link to the gatewayhub (its engine's `NotNow`), crosses the real
/// strategy lane as `StreamSubscriptionErrorKind::NotNow` (the tradehub's connection said it reads the refusal frame)
/// and the real arm, and reaches the start as `FeedRefusalClass::NotNow`, which `feed_gate::survivable_refusal`
/// matches (unit-tested in `src/feed_gate_tests.rs`): no word of it is read.
/// CONTROL below: a bridge's own refusal is not transient.
#[test]
fn a_datahub_up_over_a_gatewayhub_that_is_down_refuses_transiently_and_the_start_can_survive_it() {
    let stack = Stack::start_without_gatewayhub();
    let ctors =
        StrategyLaneFactoriesProduction::new(stack.datahub.clone(), Some(TRADE_KEY.to_vec()));
    // The probe (datahub only, plus the features it advertises for the mounted venue) passes.
    assert_eq!(
        ctors.datahub_probe(&["deribit".to_string()]).expect("production asks").check(),
        None,
        "the datahub is up and serves the lane for deribit: the probe cannot see the gatewayhub"
    );
    let err = refusal_of(&stack, &config(Venue::Deribit, "BTC-PERPETUAL", 0.5, "1m"));
    println!("deribit over a down gatewayhub, as the start reads it: {err}");
    assert_eq!(err.class, FeedRefusalClass::NotNow, "a link refusal is NOT NOW: {err}");
    // The words are the operator's, and a down link has more than one way to say it ("the link is down", "the link
    // was lost before the subscription was acknowledged"): the start decides on the class (decision 0301), and the
    // text need only name the hop that is down.
    assert!(err.text.contains("gatewayhub"), "the refusal names the hop that is down: {err}");
}

/// **CONTROL: a refusal that is the bridge's own answer is NOT transient** (a start must keep ending on a
/// bad interval), over the same stack with the gatewayhub up.
#[test]
fn a_bridges_own_refusal_is_not_transient() {
    let stack = Stack::start();
    let err = refusal_of(&stack, &config(Venue::Deribit, "BTC-PERPETUAL", 0.5, "4h"));
    assert_eq!(err.class, FeedRefusalClass::Final, "{err}");
}

/// **A datahub that cannot serve a mounted venue fails the PROBE, with its words, before any core**: the probe
/// reads the features the datahub advertised for every mounted venue, so an older or smaller build mid-deploy is a
/// held feed and not a start that dies at the first subscribe after its core is up. A venue it does serve passes.
#[test]
fn a_datahub_that_does_not_serve_a_mounted_venue_fails_the_probe_with_its_words() {
    let stack = Stack::start();
    let ctors =
        StrategyLaneFactoriesProduction::new(stack.datahub.clone(), Some(TRADE_KEY.to_vec()));
    assert_eq!(
        ctors.datahub_probe(&["deribit".to_string()]).expect("production asks").check(),
        None,
        "a venue the lane serves passes"
    );
    let why = ctors
        .datahub_probe(&["deribit".to_string(), "no-such-venue".to_string()])
        .expect("production asks")
        .check()
        .expect("a venue the datahub does not advertise fails the probe");
    assert_eq!(why.cause, vike_tradehub::feeds::FeedsDownCause::NotAnswering, "{why}");
    assert!(
        why.text.contains("no-such-venue") && why.text.contains("serves no strategy lane"),
        "the words name the venue and the missing lane: {why}"
    );
}
