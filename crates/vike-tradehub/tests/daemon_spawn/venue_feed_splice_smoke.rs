//! ⚠ **WAVE 2 OF `vike-gatewayhub` MOVED THE VENUE SOCKETS OUT OF THIS PROCESS.** The daemon takes every
//! price from the datahub's STRATEGY LANE (`vike_datahub_client::strat::DataClientStrategyLane`), which takes it from the
//! gatewayhub, so a daemon started here with no datahub has no prices to take. Three consequences for this
//! file, and the rest of it is read through them:
//!
//! - the **live splice cases** (`#[ignore]`d) need a deployed chain: a datahub with its strategy lane
//!   mounted over a gatewayhub that reaches the venue. [`Daemon::start`] points the daemon at the chain
//!   named by [`LIVE_SMOKE_DATAHUB`] (edited in by the operator running the smoke); the daemon itself
//!   reads its `config.datahub_addr` row and the hub-key store, which [`Daemon::start_with`] plants;
//! - the **credentialed-data refusal cases** now prove the OTHER half of the same gate: with no
//!   strategy-lane key in the hub-key store a live mount REFUSES, naming the key, before the ready banner
//!   (a venue's credential refusal itself is the gatewayhub's; the tradehub arms turn it into the start's
//!   refusal, proven in `src/tradehub_cli/tests/feed_splice/credentialed.rs`);
//! - the **ready banner case** runs against an in-process datahub with a scripted venue client
//!   ([`scripted_datahub`]): the real strategy-lane server, the real tube, a feed that acknowledges every
//!   subscription.
//!
//! The venue-decode and bridge-constructor chain this file's older paragraphs describe is the gatewayhub's.
//!
//! The daemon's venue-feed SPLICE — "a subscribed bar/quote actually reaches the core" — proven end to
//! end against the REAL binary and the REAL venue. A live smoke per keyless-data venue (`#[ignore]`d,
//! run explicitly), plus a deterministic startup-refusal case per credentialed-data venue (NOT
//! ignored — network-free, they gate in CI):
//!
//! ```sh
//! cargo test -p vike-tradehub --test daemon_spawn -- venue_feed_splice_smoke:: --ignored --nocapture
//! ```
//!
//! # The gap this closes
//!
//! `crates/vike-tradehub/src/tradehub_cli.rs`'s `wire_venue_feeds` is the splice between a bridge's live
//! feed and the core (`vike_tradehub_core::CoreLaneSink` onto the ingest lanes). Every venue arm in it
//! rests on pure `*_plan`/`*_arming` unit tests plus the compiler, and the paper-seam daemon tests
//! (`crates/vike-tradehub/tests/daemon/multi_mount_profile.rs`) deliberately build NO venue feed —
//! they hand-feed the core's own `bar_sender`. So before this file, no test anywhere reached the
//! path *venue socket → venue decode → `DataClientSink` → core lane → mounted strategy* for ANY
//! venue: a cross-labelled subscription, a sink wired to the wrong lane, or an arm that subscribes
//! nothing at all would disclose a healthy mount and feed the core nothing — the
//! silent-do-nothing this repo keeps designing out (`CexTicks`' doc records the exact class).
//!
//! # Why a SMOKE and not a scripted CI test — the evidence
//!
//! The deterministic route was looked at first and was structurally unavailable when this file
//! was written; the first blocker has since been CLOSED, and the other two are why the closure
//! took the shape it did:
//!
//! - CLOSED (#1438): `wire_venue_feeds` used to construct each venue's feed object ITSELF, so
//!   the only caller-injectable seam was its `wrap` parameter, which wraps the SINK, never the
//!   stream. The `StrategyLaneFactories` trait in `crates/vike-tradehub/src/tradehub_cli.rs` is exactly the
//!   feed-construction parameter this bullet once said was missing, and
//!   `crates/vike-tradehub/src/tradehub_cli/tests/feed_splice.rs` is the deterministic splice test it
//!   exists for — scripted frames through the REAL arm, in the default CI lane. This smoke keeps
//!   the half no script can prove: the dial, TLS, reconnect, and the venue's real frames.
//! - The shared driver DOES have a stream-generic entry (`vike_bridge_core::websocket_session::market`'s
//!   `run_market_on`) and `vike_bridge_core::scripted`'s `WebsocketSessionMarketStreamScript` implements
//!   `WebsocketSessionMarketStream` — but no venue feed accepts a caller-supplied stream or connect closure:
//!   `crates/bridges/deribit/src/feed/mod.rs`'s `DeribitBus` streams each
//!   name the feed's own mainnet socket (`crate::options_feed::mainnet_websocket`'s row, which the engine
//!   dials), and the bars lane additionally seeds from a REST warmup (`fetch_seed`) against the
//!   mainnet REST row no WS double covers.
//! - The venue's own half of the one market-data engine (`vike_deribit::feed::DeribitBus`: its reader, its folds and
//!   decoders) is the lane, and substituting it replaces the WHOLE lane — parse, fold, sink emission — with a stand-in:
//!   a green fake, not a test of the splice.
//!
//! So the honest test is the skipping-but-real one: the shipped binary, the live gate, the real
//! venue. Deribit was the first venue because its market plane is KEYLESS public MAINNET JSON-RPC
//! — no credential to fake, no account touched; the extension below covers the rest of
//! `FEED_ARMS` in the two shapes the venue set actually splits into.
//!
//! # Venue coverage — every live-wired arm, in exactly two shapes
//!
//! The live-wired set splits on ONE line — whether the venue's MARKET plane authenticates — and
//! that line decides what a smoke can honestly prove while exec must be the paper simulator:
//!
//! - **KEYLESS-DATA venues** — deribit, hyperliquid, binance, bybit, okx, aster, and polymarket
//!   (whose feed arm is compiled into every build since W15) — get the full splice, the deribit shape verbatim:
//!   a temp store of `paper` account rows and no credential keeps every venue's exec on the paper
//!   simulator while the venue's public data plane streams for real. Each case's
//!   own doc carries the venue-specific facts (lanes, network verdict, tick grid, and which
//!   stderr words prove the paper seam).
//! - **CREDENTIALED-DATA venues** — alpaca, ctrader, oanda, ig — cannot have their splice proven
//!   by an EMPTY-store run of this smoke, STRUCTURALLY: split-plane I9 deliberately
//!   resolves each feed's credentials through the SAME loader, tier and vars map
//!   `vike_tradehub_core::make_engine`'s exec arm reads (each `*_plan`'s doc in
//!   `crates/vike-tradehub/src/tradehub_cli.rs` states it per venue), so any store that lets the feed
//!   mount ORDINARILY also arms REAL demo exec — and the mounted `buy_hold` would place a real
//!   order on the demo account, which a validation smoke must never do. What IS provable end to
//!   end over the shipped binary with an empty store is the other half of the same design: it
//!   REFUSES the live mount at `venue_feed_plan`, before any core thread or venue socket exists,
//!   naming the exact keys — the silent-do-nothing conversion those gates exist for. Those cases
//!   are deterministic and network-free, so they are NOT `#[ignore]`d and gate in CI.
//!   The data-plane-only credential seam this bullet once said did not exist NOW EXISTS:
//!   `data_only = true` in the profile has `live_runtime` WITHHOLD that venue's keys from the exec
//!   mount after its plan resolved them (the `withhold_venue_credentials` doc in
//!   `crates/vike-tradehub-core/src/startup.rs` is the authority), so a credentialed feed can mount over
//!   paper exec BY DECLARATION. Oanda's splice is proven DETERMINISTICALLY through it
//!   (`crates/vike-tradehub/src/tradehub_cli/tests/feed_splice.rs`'s data-only case — scripted frames,
//!   fake keys, the arming-state assert); alpaca/ctrader/ig still rest on their
//!   `*_plan`/`*_arming` unit tests plus the refusal cases here, and a LIVE data-only smoke per
//!   credentialed venue (real demo keys + `data_only = true`, real feed, exec provably paper) is
//!   the weekday follow-up this file's calendar section already scopes.
//!
//! # Weekend / calendar honesty
//!
//! Every splice case here runs on a data plane that trades around the clock (crypto perps and
//! prediction books), so no case in this file is weekday-gated. The venues WITH trading
//! calendars (alpaca equities; oanda/ig/ctrader FX, whose quote lanes go silent over the
//! weekend) are exactly the credentialed-data venues above — and their cases are network-free
//! refusals, which the calendar cannot touch.
//!
//! # The paper seam, and why no order can reach any venue
//!
//! The daemon starts over an EMPTY temp settings store: absent credentials ARE the live gate, so
//! `assemble_runtime` mounts every venue's EXEC on the paper exchange even under `VIKE_TRADEHUB_LIVE=1`.
//! Each splice case ASSERTS that disclosure before trusting anything else — the CEX-shaped arms in
//! their own words ("EXEC IS NOT LIVE for {venue}"), the hyperliquid/polymarket arms through
//! `live_venues={}` on the same log line, `assemble_runtime`'s own record that NO venue got a live
//! client — so if credentials somehow leaked in, the run fails loudly rather than trading.
//!
//! ⚠ The READY BANNER is now held to that same record instead of to the profile. It reads
//! `LIVE (venue=none)` here — the live gate is on, nothing armed — and `prove_live_splice` asserts
//! it does NOT name the case's own venue. It used to assert the opposite (`LIVE (venue=<venue>)`)
//! beside the `live_venues={}` needle below, i.e. it pinned two contradictory claims about one
//! startup as a contract; that contract is what let the shipped daemon print
//! `"mode":"LIVE (venue=bybit)"` on the CI box over a NINE-venue arming record. See the driver.
//! (Deribit's authed sockets are hardcoded testnet besides — the two-networks split in
//! `crates/bridges/deribit/CLAUDE.md` — so that venue could not reach a mainnet account even with
//! keys present.)
//!
//! # What one green run proves, and what it does not
//!
//! Proven, in one pass (the deribit chain; every splice case proves the same chain with its own
//! venue's arm in the middle): profile → live gate → `venue_feed_plan`'s venue arm → `live_runtime`
//! → `wire_venue_feeds` → the venue's real feed subscribing every one of this mount's lanes
//! without error (each subscribe is `?`-checked — a refusal fails the mount and the ready banner
//! never prints) → a real venue event through the venue's own decode → the sink → the core's
//! ingest lanes → the runtime dispatching it on this mount's own key → the mounted `buy_hold`
//! submitting → the order visible in the stdout summary — and then the bounded teardown joining
//! every feed socket inside the profile deadline, exit 0.
//!
//! `buy_hold.rhai` (`crate::strategy_files::BUY_HOLD`, the strategy FILE this daemon mounts — none
//! is compiled in) acts on the FIRST bar close its mount receives (`on_bar`), so the trigger is the
//! 1m close (`BarFolder` — the successor bucket's first push IS the close signal), well inside
//! `EVENT_PATIENCE`. (The registry `buy_hold` this used to mount also acted on the first L1 quote;
//! the file has no `on_tick`, so a quote alone no longer triggers it.) Every case is
//! deliberately lane-agnostic: WHICH lane delivered first is not pinned, only that a live venue
//! event crossed the whole splice. The label-agreement half is load-bearing either way: the venue
//! lanes stamp their venue string and the caller's own symbol spelling on every emission, and the
//! runtime dispatches quotes on exactly that `(venue, symbol)` pair (bars on the interval-keyed
//! triple), so a cross-labelled subscription (the `cex_feed_wiring_pin.rs` failure class) times
//! the case out — the frames still stream, and the core dispatches none of them to the mount.
//!
//! NOT proven: the credentialed-data venues' LIVE splice (see Venue coverage above — their
//! refusal cases prove the gate, not the feed; oanda's splice is proven scripted through the
//! data-only seam, and the live dial stays the weekday follow-up), and any venue arm on a day
//! its route refuses.
//!
//! ⚠ The splice cases need outbound wss/https to each venue's public data hosts (each case's doc
//! names the venue's own caveats). There is deliberately NO self-skip on network failure: these
//! smokes are keyless, so running one at all is the operator's statement that the network is
//! expected to be there — a dead route should FAIL the run, not green-skip it (the keyless
//! `deribit_klines_live_smoke` precedent).

use crate::daemon_profile_seed;
use crate::temp_project;
use vike_data::DataClientBuilder;

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use temp_project::temp_dir;

use std::net::TcpListener;
use vike_data::{
    DataClient, DataClientError, DataClientSubscriptionId, HistoryStore, HistoryStoreMemory,
};
use vike_datahub::feeds::{DataClientBrokerSharing, FeedBroker};
use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
use vike_datahub::strat::{StrategyLane, StrategyLaneLimits};
use vike_hub_protocol::auth::HubKeys;
use vike_log::reaper::Reaper;
use vike_marketdata::Symbol;

/// The strategy-lane key the in-process datahub verifies and the spawned daemon holds.
pub(crate) const SMOKE_TRADE_KEY: &str = "smoke-datahub-strategy-lane-key";

/// A venue client that acknowledges every subscription and delivers nothing: enough for a daemon to
/// finish wiring its feeds against a real strategy lane.
pub(crate) struct AcknowledgingClient(pub(crate) u64);

impl DataClient for AcknowledgingClient {
    fn subscribe_bars(
        &mut self,
        _s: vike_marketdata::Symbol,
        _i: vike_marketdata::interval::BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.0 += 1;
        Ok(DataClientSubscriptionId(self.0))
    }
    fn subscribe_quotes(
        &mut self,
        _s: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.0 += 1;
        Ok(DataClientSubscriptionId(self.0))
    }
    fn subscribe_trades(
        &mut self,
        _s: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.0 += 1;
        Ok(DataClientSubscriptionId(self.0))
    }
    fn subscribe_book(&mut self, _s: Symbol) -> Result<DataClientSubscriptionId, DataClientError> {
        self.0 += 1;
        Ok(DataClientSubscriptionId(self.0))
    }
    fn unsubscribe(&mut self, _id: DataClientSubscriptionId) {}
    fn shutdown(&mut self) {}
}

/// A real datahub server on loopback with its strategy lane mounted over [`AcknowledgingClient`]s, serving
/// `venues`. Returns its address; the server thread lives for the test process.
fn scripted_datahub(venues: &[&str]) -> String {
    scripted_datahub_with(Box::new(|_venue, _sink| Ok(Box::new(AcknowledgingClient(0)))), venues)
}

/// [`scripted_datahub`] over the venue clients `builder` makes (a test that pushes prices keeps the sink).
pub(crate) fn scripted_datahub_with(builder: DataClientBuilder, venues: &[&str]) -> String {
    let broker = FeedBroker::new(builder, |_| DataClientBrokerSharing::Shared);
    let hub = StrategyLane::new(
        broker,
        venues.iter().map(|v| (*v).to_string()).collect(),
        None,
        StrategyLaneLimits::PRODUCTION,
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind the scripted datahub");
    let addr = listener.local_addr().expect("addr").to_string();
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let keys = HubKeys::new(b"smoke-observe".to_vec(), b"smoke-control".to_vec())
        .with_trade(SMOKE_TRADE_KEY.as_bytes().to_vec());
    let lanes = ServerLanes { strat: Some(hub), ..ServerLanes::default() };
    std::thread::spawn(move || {
        let _ = serve_with_lanes(
            listener,
            store,
            None,
            Some(keys),
            None,
            None,
            lanes,
            None,
            ServerTimings::PRODUCTION,
        );
    });
    addr
}

/// The datahub a LIVE (`#[ignore]`d) run dials: `Some((addr, strategy_lane_key))` of a deployed chain —
/// a datahub with its strategy lane mounted over a gatewayhub that reaches the venue — edited in by the
/// operator running the smoke. `None` is the committed value, and a live case then fails at startup
/// naming the missing strategy-lane key, which is the truth: this process has no venue socket of its own.
/// (Not an environment read: the settings registry would have to know the name.)
const LIVE_SMOKE_DATAHUB: Option<(&str, &str)> = None;

/// How long to wait for startup facts (ready banner, feed-subscribed disclosure) — and, on the
/// credentialed-data venues, for the startup REFUSAL itself. These are network-free — a keyless
/// subscribe only spawns threads, and a refusal happens before any thread — so this bound is
/// about a loaded box, not the venue.
const STARTUP_PATIENCE: Duration = Duration::from_secs(60);

/// How long to wait for a LIVE venue event to reach the core. In practice the venue-throttled
/// L1 quote lands within seconds of the quote lane connecting; the slowest honest trigger is the
/// 1m bar close (the successor bucket's first push, per `BarFolder`), which lands shortly after
/// the next minute boundary — this bound is several times that, for a loaded box or a slow dial.
const EVENT_PATIENCE: Duration = Duration::from_secs(300);

/// How long to wait for the daemon to exit after the `shutdown` word — must comfortably exceed the
/// profile's `shutdown_deadline_ms` below.
const EXIT_PATIENCE: Duration = Duration::from_secs(60);

/// The started daemon: the child, the project root it runs in, its stdout protocol lines,
/// everything it has logged to stderr, and the stdout lines already consumed (kept for failure
/// dumps).
struct Daemon {
    child: Reaper,
    /// The temp project root, held so its `Drop` removes the tree at the end of the case.
    /// ⚠ Declared AFTER `child` deliberately: fields drop in declaration order, so the reaper
    /// kills and reaps the daemon BEFORE the directory it was started in is removed — a running
    /// process's working directory cannot be deleted at all on Windows, and deleting it out from
    /// under a live daemon is a race on unix.
    _root: tempfile::TempDir,
    lines: Receiver<String>,
    seen: Vec<String>,
    stderr: Arc<Mutex<String>>,
}

impl Daemon {
    /// Start the shipped binary in LIVE mode over a single-mount `venue` `buy_hold` profile, with
    /// a temp settings store of `paper` rows and no credential (⇒ every venue's exec on the paper simulator — or, on a
    /// credentialed-data venue, the plan REFUSAL) and stdin piped open (the `shutdown` word is
    /// the teardown trigger). The retired `{VENUE}_MAINNET` variables are cleared because a set one is a
    /// deliberate startup REFUSAL, and the log filters are cleared so the default `info` console
    /// level carries the arming disclosures these tests assert on.
    fn start(venue: &str, symbol: &str, tick_size: f64) -> Self {
        Self::start_with(venue, symbol, tick_size, LIVE_SMOKE_DATAHUB)
    }

    /// [`Daemon::start`] with the datahub the daemon takes its prices from: `Some((addr, trade_key))`
    /// plants the `config.datahub_addr` row and the strategy-lane key in the hub-key store; `None` leaves
    /// both absent, which is the refusal the credentialed cases assert.
    fn start_with(
        venue: &str,
        symbol: &str,
        tick_size: f64,
        datahub: Option<(&str, &str)>,
    ) -> Self {
        let root = temp_dir("feed_splice");
        let dir = root.path();
        // The LIVE gate is the `flags.tradehub_live` ROW (decision 0111: the variable refuses
        // startup). Planted FIRST: `plant_settings_rows` replaces every settings table, the
        // `venue_setting` row below included.
        vike_secrets::plant_settings_rows(
            &dir.join("settings"),
            &vike_secrets::StoredSettings {
                settings: [
                    Some(("flags", "tradehub_live", "true".to_string())),
                    datahub.map(|(addr, _)| ("config", "datahub_addr", format!("\"{addr}\""))),
                ]
                .into_iter()
                .flatten()
                .map(|(section, key, value)| vike_secrets::SettingRow {
                    section: section.to_string(),
                    key: key.to_string(),
                    value,
                })
                .collect(),
                ..Default::default()
            },
        )
        .expect("plant the live-gate row");
        // A hyperliquid mount's symbol must be on the venue's KEPT instrument list (owner, 2026-11-13), which the
        // datahub writes beside the settings: this project runs none, so it keeps a one-row list itself, the coin of
        // the user name `symbol` as the perpetual hyperliquid lists it, named as the datahub's write stores it, and
        // mounts that row's USER name (decision 0290: the coin `BTC` is `BTCUSDC.P`).
        let kept = (venue == "hyperliquid").then(|| {
            let perpetual = vike_model::ContractPerp {
                margining: vike_model::Margining::Linear,
                settle: vike_model::Asset::USDC,
                value_currency: None,
                funding_interval_ms: None,
                settling_ms: None,
            };
            let coin = symbol.strip_suffix("USDC.P").unwrap_or(symbol);
            vike_catalog::spelled(vec![vike_model::Instrument::new(
                vike_model::Venue::Hyperliquid,
                coin,
                coin,
                "USDC",
                vike_model::Contract::Perp(perpetual),
            )])
        });
        let mounted = match &kept {
            Some(rows) => {
                vike_catalog::user_name_of_row(&rows[0]).expect("a perpetual has a user name")
            }
            None => symbol.to_string(),
        };
        // ⚠ 0086: the daemon reads no profile FILE any more — the ACTIVE daemon-profile ROW is the
        // only source. Seed one from the SAME profile text this test always wrote.
        daemon_profile_seed::seed_active_daemon_profile_with_paper_accounts(
            &dir.join("settings"),
            "feed-splice",
            &format!(
                "venue = \"{venue}\"\n\
                 asset_class = \"CryptoPerp\"\n\
                 symbol = \"{mounted}\"\n\
                 interval = \"1m\"\n\
                 tick_size = {tick_size}\n\
                 \n\
                 [strategy]\n\
                 file = \"buy_hold.rhai\"\n\
                 \n\
                 [strategy.params]\n\
                 size = {{ order_units = 0.001 }}\n\
                 \n\
                 [daemon]\n\
                 summary_ms = 1000\n\
                 shutdown_deadline_ms = 20000\n"
            ),
        );
        if let Some(instruments) = kept {
            let list = vike_catalog::VenueInstrumentList {
                venue: venue.to_string(),
                refreshed_ms: Some(1),
                truncated: false,
                last_error: None,
                last_try_ms: None,
                instruments,
                added_by_operator: Vec::new(),
            };
            let instruments = dir.join(vike_paths::state_path::PROJECT_INSTRUMENTS_DIR);
            std::fs::create_dir_all(&instruments).expect("create the kept-list folder");
            std::fs::write(
                instruments.join("hyperliquid.json"),
                serde_json::to_vec(&list).expect("a kept list serializes"),
            )
            .expect("write the kept list");
        }
        if let Some((_, key)) = datahub {
            vike_secrets::save_credentials_to_store_unjournalled(
                &dir.join("settings"),
                vike_secrets::StoreTable::HubKey,
                &[(vike_hub_protocol::auth::DATAHUB_TRADE_KEY_ENV.to_string(), key.to_string())],
                vike_secrets::CredentialUpsertIntent::Add,
            )
            .expect("file the strategy-lane key");
        }
        // Polymarket's egress must be PINNED direct, not merely un-configured: the resolution
        // DEFAULTS to a SOCKS tunnel at 127.0.0.1:1080, and a test box runs none (measured on the CI box:
        // every daemon-side CLOB dial "Connection refused" while the mount looked healthy). Since
        // decision 0095 that is a settings ROW the daemon declares to the bridge — a variable would
        // refuse startup.
        vike_secrets::set_venue_setting_in_unjournalled(
            &dir.join("settings"),
            "polymarket",
            None,
            &vike_venues::venue_fields::SOCKS_PROXY,
            "direct",
        )
        .expect("pin polymarket egress direct");

        let mut command = Command::new(env!("CARGO_BIN_EXE_vike-tradehub"));
        command
            .current_dir(dir)
            .stdin(Stdio::piped()) // held open; the `shutdown` word drives the teardown
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("VIKE_SETTINGS_DIR", dir.join("settings"))
            .env_remove("VIKE_STATE_ROOT")
            .env_remove("VIKE_TRADEHUB_LIVE")
            .env("VIKE_LOG_DIR", dir.join("logs"))
            .env_remove("VIKE_LOG_FILE_LEVEL")
            .env_remove("VIKE_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_ADDR")
            .env_remove("VIKE_TRADEHUB_CONTROL")
            .env_remove("VIKE_RUN_PROFILE")
            .env_remove("VIKE_RECONCILE")
            .env_remove("RUST_LOG")
            .env_remove("VIKE_LOG")
            // Decision 0095 deleted the four `{VENUE}_MAINNET` switches — none of them selects a
            // network any more (this test writes no `account` row, so every venue's account is
            // `paper`, which is what pins the DEMO/TESTNET verdicts each case below
            // asserts). These four removals stay for a DIFFERENT reason now: a set retired
            // variable is a hard startup REFUSAL (`vike_config::REMOVED_ENV`), and a value leaking
            // in from the runner's shell must not turn this smoke's spawn into a refusal case.
            .env_remove("BINANCE_MAINNET")
            .env_remove("BYBIT_MAINNET")
            .env_remove("OKX_MAINNET")
            .env_remove("HYPERLIQUID_MAINNET")
            .env_remove("POLY_EXEC")
            .env_remove("POLY_RECONCILE")
            .env_remove("POLY_WS_PROXY_ENABLED")
            // A set removed variable is a deliberate startup REFUSAL (`vike_config::REMOVED_ENV`),
            // and the refusal cases below must fail on the CREDENTIAL refusal, never a stale one.
            .env_remove("VIKE_SECRETS_PASSPHRASE");
        // Every variable this build REFUSES (`vike_config::REMOVED_ENV` — decision 0095 added the
        // mainnet switches and the Polymarket ones) must not leak in from the runner's shell and stop
        // the daemon on a refusal no case here is about.
        for r in vike_config::REMOVED_ENV {
            command.env_remove(r.var);
        }
        let mut child = command.spawn().expect("spawn vike-tradehub");

        // Both pipes drained on their own threads — an undrained pipe fills its kernel buffer and
        // the daemon then blocks writing to it, which would look exactly like a dead feed.
        let (tx, lines) = mpsc::channel();
        let stdout = child.stdout.take().expect("piped stdout");
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&stderr);
        let err_pipe = child.stderr.take().expect("piped stderr");
        std::thread::spawn(move || {
            for line in BufReader::new(err_pipe).lines().map_while(Result::ok) {
                let mut buffer = sink.lock().expect("stderr buffer");
                buffer.push_str(&line);
                buffer.push('\n');
            }
        });

        Daemon { child: Reaper(child), _root: root, lines, seen: Vec::new(), stderr }
    }

    fn log(&self) -> String {
        self.stderr.lock().expect("stderr buffer").clone()
    }

    fn dump(&self) -> String {
        format!("stdout so far:\n{}\nstderr so far:\n{}", self.seen.join("\n"), self.log())
    }

    /// Consume stdout lines until `hit` returns true for one, or `patience` runs out — a dead
    /// daemon closes the pipe, so this never hangs past the deadline.
    fn wait_stdout(&mut self, patience: Duration, what: &str, mut hit: impl FnMut(&str) -> bool) {
        let deadline = Instant::now() + patience;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left.max(Duration::from_millis(1))) {
                Ok(line) => {
                    let found = hit(&line);
                    self.seen.push(line);
                    if found {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    panic!("no {what} within {patience:?}; {}", self.dump())
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("the daemon died before {what}; {}", self.dump())
                }
            }
        }
    }

    /// Wait until the accumulated stderr contains `needle` — the arming disclosures ride the
    /// tracing console layer, not the stdout protocol.
    fn wait_stderr_contains(&self, patience: Duration, needle: &str) {
        let deadline = Instant::now() + patience;
        while !self.log().contains(needle) {
            assert!(
                Instant::now() < deadline,
                "stderr never contained {needle:?} within {patience:?}; {}",
                self.dump()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Poll until the daemon exits (`why` names what the exit is expected FOR in the failure
    /// message), or fail with the full output dump.
    fn wait_exit(&mut self, patience: Duration, why: &str) -> std::process::ExitStatus {
        let deadline = Instant::now() + patience;
        loop {
            match self.child.0.try_wait().expect("try_wait") {
                Some(status) => return status,
                None if Instant::now() >= deadline => {
                    panic!("the daemon was still running {patience:?} {why}; {}", self.dump())
                }
                None => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// Bounded teardown through the stdio control word: every feed socket stops + joins inside
    /// the profile deadline and the process exits cleanly.
    fn shutdown_cleanly(mut self) {
        {
            let stdin = self.child.0.stdin.as_mut().expect("piped stdin");
            stdin.write_all(b"shutdown\n").expect("write the shutdown word");
            stdin.flush().expect("flush stdin");
        }
        let status = self.wait_exit(EXIT_PATIENCE, "after the shutdown word");
        assert!(status.success(), "the daemon must exit cleanly after `shutdown`, got {status:?}");
    }
}

/// The whole splice for one KEYLESS-DATA venue, one pass — the module doc's chain with `venue`'s
/// own `wire_venue_feeds` arm in the middle. `disclosures` are the stderr facts that must land
/// before the splice is trusted: the arm's own feed-subscribed words plus this mount's
/// paper-exec proof (each test's doc says which words, and why those).
fn prove_live_splice(venue: &str, symbol: &str, tick_size: f64, disclosures: &[&str]) {
    let mut daemon = Daemon::start(venue, symbol, tick_size);

    // 1. THE READY BANNER — and what it must say is what ARMED, which over this harness's EMPTY
    //    store is nothing at all.
    //
    // ⚠ THIS ASSERTION IS INVERTED FROM WHAT IT WAS, AND THE INVERSION IS THE POINT. It used to
    // demand `LIVE (venue={venue})` — the venue this smoke's PROFILE mounts — while step 2 below
    // demanded `live_venues={}` from the SAME startup. Those are contradictory statements about one
    // process: the first says this venue trades live, the second is `assemble_runtime`'s own record that
    // no venue got a live exec client. Pinning both as a contract is what kept the banner printing
    // a set the mount had never armed, and made a green test the evidence that it was correct. The
    // shape reached production: the CI box's daemon logged a NINE-venue `live_venues` record under
    // `"mode":"LIVE (venue=bybit)"`, its profile's one venue.
    //
    // So the two must now AGREE, and the agreement is asserted in both directions: the banner names
    // the empty-set sentinel, and it does NOT name this case's venue. Nothing about the splice this
    // driver exists to prove is relaxed — steps 2-4 are untouched, and step 3 still requires a real
    // venue event to cross the whole wiring into the mounted strategy.
    let mut banner = String::new();
    daemon.wait_stdout(STARTUP_PATIENCE, "ready banner", |line| {
        let hit = line.contains("\"kind\":\"ready\"");
        if hit {
            banner = line.to_string();
        }
        hit
    });
    assert!(
        banner.contains("\"mode\":\"LIVE (venue=none)\""),
        "the live gate is ON over an EMPTY credential store, so nothing can have armed and the \
         banner must say so: {banner}"
    );
    assert!(
        !banner.contains(&format!("venue={venue}")),
        "the banner named this smoke's PROFILE venue ({venue}) — that is the set the profile \
         mounts, not the set that armed, and over an empty store nothing armed: {banner}"
    );

    // ...and the banner's claim must match `assemble_runtime`'s OWN record from the same startup. This is
    // the cross-check the old contract made impossible: one authority on stdout, one on stderr,
    // asserted to agree rather than each asserted alone.
    daemon.wait_stderr_contains(STARTUP_PATIENCE, "live_venues={}");

    // 2. The feed arm ran and the exec seam is disclosed PAPER — the assertion that turns a
    //    credential leak into a loud failure instead of a trade. Every needle is the arm's own
    //    wording (or `assemble_runtime`'s own `live_venues` record, rendered on the same log line — the
    //    cases that name it are repeating the driver's universal assert above as their own
    //    documented paper proof, which is why their docs still cite it).
    for needle in disclosures {
        daemon.wait_stderr_contains(STARTUP_PATIENCE, needle);
    }

    // 3. THE SPLICE: a live venue event reaches the core and the mounted strategy acts.
    //    `buy_hold.rhai` submits from flat on the first bar close its mount receives —
    //    and this daemon has no other feed and no other order source (no operator command is
    //    sent, reconcile is off), so `orders >= 1` in the summary is equivalent to "a live venue
    //    feed event arrived at the core through the daemon's own wiring, labelled for this
    //    mount's dispatch key". A REST warmup cannot fake it: the runtime's `BarSeed` arm
    //    stores history and drives no strategy — only a live-lane event does.
    daemon.wait_stdout(
        EVENT_PATIENCE,
        "summary with the strategy's order (a live venue event reached the core)",
        |line| {
            if !line.contains("\"kind\":\"summary\"") {
                return false;
            }
            let v: serde_json::Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(_) => return false,
            };
            let orders = v["orders"].as_u64().unwrap_or(0);
            let positions = v["positions"].as_u64().unwrap_or(0);
            orders >= 1 || positions >= 1
        },
    );

    // 4. Bounded teardown through the stdio control word.
    daemon.shutdown_cleanly();
}

/// [`prove_live_splice`] for one CEX-arm venue (binance, bybit, okx, aster): the disclosures are
/// the CEX arm's own feed-subscribed words, its "EXEC IS NOT LIVE" sentence
/// and `assemble_runtime`'s own `live_venues={}` record. Each case's doc says
/// why its tier and tick are those.
fn prove_cex_splice(venue: &str, tick_size: f64) {
    prove_live_splice(
        venue,
        vike_secrets::fixture_account_symbol(venue)
            .unwrap_or_else(|| panic!("a {venue} account states a symbol")),
        tick_size,
        &[
            &format!("{venue} feed subscribed (klines + quote/trade/book"),
            &format!("EXEC IS NOT LIVE for {venue}"),
            "live_venues={}",
        ],
    );
}

/// DERIBIT — the first venue proven (PR #1432), unchanged in substance: KEYLESS public MAINNET
/// JSON-RPC on the widest arm this daemon mounts (bars + quotes + trades + the lossless L2 book —
/// `crates/vike-tradehub/src/tradehub_cli.rs`'s `deribit_arming` states the lane set). tick_size 0.5 is
/// the venue's own BTC-PERPETUAL grid. The paper proof is the arm's own words — this arm
/// discloses "EXEC IS NOT LIVE" explicitly, and deribit's authed sockets are hardcoded testnet
/// besides.
#[test]
#[ignore = "live smoke: the shipped daemon dials real Deribit MAINNET public market data \
            (keyless; exec arms nothing over an empty credential store); run explicitly with \
            --ignored"]
fn a_live_deribit_event_reaches_the_core_through_the_daemons_own_feed_wiring() {
    prove_live_splice(
        "deribit",
        vike_secrets::fixture_account_symbol("deribit").expect("a deribit account states a symbol"),
        0.5,
        &["deribit feed subscribed (keyless MAINNET bars", "EXEC IS NOT LIVE for deribit"],
    );
}

/// HYPERLIQUID — the daemon's original live venue, and the second keyless-data splice.
///
/// - Lanes: the HL arm in `wire_venue_feeds` subscribes bars + quotes + trades (no book pump — the
///   feed is the one market-data engine over `vike_hyperliquid::feed::HyperliquidBus` alone), so the trigger is the venue's L1
///   quote with the 1m close as the quiet-book fallback — exactly `buy_hold`'s two verbs.
/// - Network: this test writes no `account` row, so hyperliquid's account is `paper` and `venue_feed_plan`'s HL arm resolves TESTNET (decision 0095:
///   `VenueNetwork::for_tier`'s answer below `live`), so the case pins the DEFAULT shape —
///   `network=Testnet` on the arm's own log line — rather than declaring the venue `live` to
///   chase a busier book.
/// - Paper proof: this arm's disclosure carries no "EXEC IS NOT LIVE" phrase (only the CEX-shaped
///   arms say it in words), so the proof is `live_venues={}` on the same line —
///   `vike_tradehub_core::assemble_runtime`'s OWN record that no venue got a live client.
/// - tick_size only passes validation here: the HL arm sizes no book grid from it.
#[test]
#[ignore = "live smoke: the shipped daemon dials real Hyperliquid TESTNET public market data \
            (keyless; exec arms nothing over an empty credential store); run explicitly with \
            --ignored"]
fn a_live_hyperliquid_event_reaches_the_core_through_the_daemons_own_feed_wiring() {
    prove_live_splice(
        "hyperliquid",
        vike_secrets::fixture_account_symbol("hyperliquid")
            .expect("a hyperliquid account states a symbol"),
        1.0,
        &[
            "Hyperliquid feed subscribed (bars + quotes + trades)",
            "network=Testnet",
            "live_venues={}",
        ],
    );
}

/// BINANCE — the first CEX-arm splice: the kline lane plus the SPOT `@bookTicker`+`@trade`+`@depth`
/// pump, both held on the gatewayhub's `MarketDataEngines::binance` (the pump by `hold_ticks`), both keyless
/// public MAINNET (the venue's demo tier serves no public market WS — `venue_feed_plan`'s CEX
/// block records the demo-exec-over-mainnet-prices shape).
///
/// - Paper proof: the CEX arm says it in words, with the tier `make_engine` would actually
///   consult — no `account` row is written, so the account is `paper`, `cex_arming`
///   resolves DEMO, and the disclosure reads "no DEMO credentials".
/// - tick_size 0.01 is the venue's BTCUSDT spot grid; it sizes the pump's `L2Book` and the
///   maker grid alike (`cex_plan`'s tick refusal is about exactly this number).
/// - ⚠ Geography can refuse this venue at the network level (the FUTURES WS is known silently
///   blocked from DE boxes; this mount's pump is SPOT, which has been reachable). A step-3
///   timeout under a healthy subscribe disclosure is evidence about the route, not the splice —
///   record it, never fake it.
#[test]
#[ignore = "live smoke: the shipped daemon dials real Binance MAINNET public spot market data \
            (keyless; exec arms nothing over an empty credential store); run explicitly with \
            --ignored"]
fn a_live_binance_event_reaches_the_core_through_the_daemons_own_feed_wiring() {
    prove_cex_splice("binance", 0.01);
}

/// BYBIT — the second CEX-arm splice. ⚠ The two lanes deliberately reach DIFFERENT instruments
/// under one `BTCUSDT` string (`venue_feed_plan`'s bybit arm carries the whole argument): the
/// pump (`hold_ticks` on `MarketDataEngines::bybit`) connects the LINEAR PERP public WS — matching the perp
/// engine `assemble_runtime` mounts — while the kline lane's `perp_split` maps the suffix-less symbol
/// to SPOT klines, whose close occupies only `PriceBoard::resolve`'s last rung. Lane-agnostic as
/// ever, the case is satisfied by whichever lane delivers first (in practice the perp L1 quote).
///
/// - Paper proof: the CEX arm's own words at the DEMO tier (no `account` row written, so
///   the account is `paper`), plus `live_venues={}`.
/// - tick_size 0.1 is the venue's BTCUSDT linear-perp grid.
#[test]
#[ignore = "live smoke: the shipped daemon dials real Bybit MAINNET public linear-perp market \
            data (keyless; exec arms nothing over an empty credential store); run explicitly \
            with --ignored"]
fn a_live_bybit_event_reaches_the_core_through_the_daemons_own_feed_wiring() {
    prove_cex_splice("bybit", 0.1);
}

/// OKX — the third CEX-arm splice: the SWAP instrument (`BTC-USDT-SWAP`), one symbol on both
/// lanes (klines + the `bbo-tbt`/`trades`/`books5` pump `hold_ticks` holds on `MarketDataEngines::okx`),
/// keyless public MAINNET.
///
/// - Paper proof: the CEX arm's own words at the DEMO tier (no `account` row written, so
///   the account is `paper`), plus `live_venues={}`.
/// - tick_size 0.1 is the venue's BTC-USDT-SWAP price grid. (The venue's CONTRACT-vs-BASE qty
///   split lives on the exec side and cannot matter here: exec is the paper book.)
#[test]
#[ignore = "live smoke: the shipped daemon dials real OKX MAINNET public swap market data \
            (keyless; exec arms nothing over an empty credential store); run explicitly with \
            --ignored"]
fn a_live_okx_event_reaches_the_core_through_the_daemons_own_feed_wiring() {
    prove_cex_splice("okx", 0.1);
}

/// ASTER — the fourth CEX-arm splice, the binance fork on the `.P` perp spelling
/// (`BTCUSDT.P`; both lanes split it to the exchange's wire symbol while every emission keeps
/// the mounted spelling `accepts_symbol` dispatches on — `vike_aster::feed::tick`'s
/// `pump_wire`).
///
/// - Data plane: keyless MAINNET reads BY CHOICE (`wire_venue_feeds` pins `Environment::Live`
///   on both lanes; a testnet exists, and the arm's comment carries why it is not used).
/// - ⚠ The account-safety rule for this venue is a CREDENTIAL rule (root CLAUDE.md's aster
///   paragraph: exclude aster from validation runs by WITHHOLDING its creds), and this case IS
///   that rule: the EMPTY store is what makes an authenticated mainnet call impossible — the
///   run touches only the public market stream, and exec discloses paper at the TESTNET tier
///   (aster has no `{VENUE}_MAINNET` flag; absent LIVE creds resolve the testnet tier, so the
///   disclosure reads "no TESTNET credentials").
/// - tick_size 0.1 is the venue's BTCUSDT perp grid (the binance-futures fork's tick).
#[test]
#[ignore = "live smoke: the shipped daemon dials real Aster MAINNET public perp market data \
            (keyless reads; exec arms nothing over an empty credential store — no ASTER_* key \
            exists in it, so no authenticated call is possible); run explicitly with --ignored"]
fn a_live_aster_event_reaches_the_core_through_the_daemons_own_feed_wiring() {
    prove_cex_splice("aster", 0.1);
}

/// Resolve one QUOTED outcome token + its venue tick off the public CLOB, dialling DIRECT — the
/// `discover_token` shape `crates/bridges/polymarket/tests/polymarket_smokes/polymarket_execution_mount_smoke.rs` uses:
/// `/sampling-markets` (the liquidity-rewards program — actively quoted books by construction),
/// then a `/midpoint` probe per candidate accepting a mid away from the pinned extremes. A token
/// id baked into this file would be stale within the minute — `crates/vike-venues/src/venue_wiring.rs`'s `VENUE_WIRING`
/// polymarket row is EMPTY for exactly that reason (the mount is account-wide; only a profile
/// names a token) — and the plain `/markets` page-1 pick was MEASURED insufficient on the CI box:
/// its first market was a dead book (the same token on both runs), the subscribe succeeded, and
/// no event ever derived a quote. A midpoint near 0 or 1 is treated as dead too: a settled
/// market keeps a one-sided book pinned at the extreme, and this smoke needs a book that will
/// actually derive an L1 quote.
fn resolve_live_polymarket_market() -> (String, f64) {
    use vike_bridge_core::transport::RestTransport;
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VenueUrls};
    // The release's seed CLOB row: a smoke reads no store.
    let seed = VenueUrls::seed("polymarket");
    let clob = seed.url(UrlType::Live, UrlChannel::Trade, UrlProtocol::Rest, "").expect("CLOB row");
    let transport = vike_bridge_core::transport::UreqTransport::new("polymarket");
    let page = transport.public(clob, "/sampling-markets", &[]).expect("GET /sampling-markets");
    let markets = vike_polymarket::parse_markets(&page);
    let market = markets
        .iter()
        .filter(|m| !m.tokens.is_empty())
        .find(|m| {
            transport
                .public(clob, "/midpoint", &[("token_id", m.tokens[0].token_id.word())])
                .ok()
                .and_then(|v| v.get("mid")?.as_str()?.parse::<f64>().ok())
                .is_some_and(|mid| (0.05..=0.95).contains(&mid))
        })
        .expect("a sampling market whose first token has a mid-range midpoint");
    let tick = if market.tick_size.is_finite() && market.tick_size > 0.0 {
        market.tick_size
    } else {
        0.001
    };
    (market.tokens[0].token_id.word(), tick)
}

/// POLYMARKET — the splice of the polymarket feed arm (compiled into every build since W15; the live
/// case is `#[ignore]`d and reaches the venue through a deployed datahub). Not the CEX shape and not the HL shape: ONE
/// `subscribe_book` drives everything through `vike_tradehub_core::TickSink` — the book-derived L1 quote
/// onto the tick lane (the trigger here: the CLOB WS answers a subscribe with a book snapshot,
/// so the first quote derives within seconds) and synth bars from its `TickBarSynthesizer` as
/// the fallback cadence.
///
/// - Paper proof: `live_venues={}` (this arm's disclosure carries no per-state exec phrase —
///   its static tail names the full gate stack real orders would additionally need:
///   flags.poly_exec + POLY_PRIVATE_KEY + the Dublin egress; all three are absent here, and
///   `POLY_EXEC` is explicitly removed from the child env — a stale one would refuse startup).
/// - The symbol is a LIVE token resolved at run time ([`resolve_live_polymarket_market`]), so
///   the case cannot rot with a market's resolution.
/// - ⚠ Geography and the ROUTE: Polymarket is US-geo-blocked, so a box in a blocked region sets
///   `venue.polymarket.proxy_enabled = true` for the arbdub SOCKS tunnel at 127.0.0.1:1080
///   (`crates/vike-venues/src/venue_fields.rs`'s `polymarket_proxy_url`; OFF by default since the
///   owner's ruling of 2026-11-22). A test lane runs no tunnel, and the first the CI box run (then ON by
///   default) proved the failure shape: a healthy-looking mount whose every daemon-side CLOB dial
///   dies with "Connection refused". The harness pins
///   `venue.polymarket.socks_proxy = direct` (a settings row, decision 0095), so this smoke
///   tests the VENUE, not the route — run it from a
///   box the venue's WS actually serves; a US box needs the Dublin route, which this case
///   deliberately does not arm.
///
/// ⚠ RUN RECORD 2026-08-22 (the CI box, direct egress): NOT yet proven — the venue's market WS
/// delivered NOTHING from that box while its REST answered fine. The daemon run showed the
/// full healthy shape (ready banner, feed disclosure, `live_venues={}`) and then a frozen
/// snapshot seq with `orders:0` for the whole 300s window; the failure was isolated to the
/// ROUTE, not this wiring, by running the bridge's own proven book smoke
/// (`crates/bridges/polymarket/tests/polymarket_smokes/market_ticks_live_smoke.rs`'s
/// `market_websocket_delivers_book_and_quote`) on the same box with the same direct egress — it
/// failed identically: "no book+quote after 30s (books=0, quotes=0) — token quiet or WS
/// down?" on a sampling-market token with a mid-range midpoint. With the Dublin tunnel
/// parked, no box we run today reaches the CLOB WS, so this case awaits a working route; a
/// green run of the bridge smoke from a box is the precondition for expecting this one green
/// there.
#[test]
#[ignore = "live smoke: the shipped daemon dials the real Polymarket CLOB public market channel \
            (keyless; exec arms nothing over an empty credential store — flags.poly_exec off besides); \
            run explicitly with --ignored, from a non-US box"]
fn a_live_polymarket_event_reaches_the_core_through_the_daemons_own_feed_wiring() {
    let (token, tick) = resolve_live_polymarket_market();
    prove_live_splice(
        "polymarket",
        &token,
        tick,
        &["Polymarket feed subscribed (book → derived L1 quote)", "live_venues={}"],
    );
}

/// **THE READY BANNER, BLACK-BOX, OVER THE SHIPPED BINARY — the one CI-gated proof that the string
/// `main` prints is the ARMING RECORD and not the profile's mount set.**
///
/// Everything else that gates this property gates a piece of it: `main.rs`'s `ready_mode_line` unit
/// tests gate the RENDERING, and `tradehub_cli::tests::feed_splice`'s
/// `the_ready_banner_names_the_arming_record_not_the_venue_the_profile_starts` gates that a REAL
/// mount's record differs from the profile's set and that the renderer follows the record. Neither
/// can reach `main`'s own binding of the two, and that binding is exactly where the defect lived —
/// `live_runtime`'s third return was discarded and the banner was built from `mount_venues`. So this
/// runs the real daemon and reads its real stdout.
///
/// The profile names ONE venue (hyperliquid). The store is EMPTY, so nothing arms, and the two sets
/// therefore differ: a banner built from the profile reads `LIVE (venue=hyperliquid)` — which is
/// what the pre-fix binary printed here, beside its own `live_venues={}` — and a banner built from
/// the record reads `LIVE (venue=none)`. Both directions are asserted, because "does not name
/// hyperliquid" alone would also pass on a banner that named some other venue.
///
/// # Why this one is NOT `#[ignore]`d while every splice case above is
///
/// The splice cases wait for a live venue EVENT and are therefore network-bound. This case waits
/// only for a startup line: a keyless subscribe spawns threads and returns (this file's
/// `STARTUP_PATIENCE` doc states it — the network work happens inside each lane's own thread, the
/// deribit REST warmup included), so the banner prints whether or not the dial ever succeeds. The
/// daemon's feed threads DO attempt a hyperliquid TESTNET public dial as a side effect; nothing here
/// waits on it or asserts anything about it, and this harness writes no `account` row, so
/// every account is `paper`, the dial is TESTNET, and no account is involved.
///
/// It is torn down by the [`Reaper`] rather than through the `shutdown` word ON PURPOSE: a clean
/// teardown joins the feed sockets, which on a box with no route puts a bounded-deadline exit code
/// in the path of an assertion about a startup string. The bounded teardown has its own coverage
/// (`sigterm_stop`, and the splice cases' `shutdown_cleanly`); this case must not depend on it.
#[test]
fn the_ready_banner_names_what_armed_not_the_venue_the_profile_starts() {
    // The PRECONDITION is keyed on the PROFILE, not on the banner under test: the whole premise is
    // that the profile names a real venue which the banner must then decline to name. If this venue
    // ever stopped being live-wired, the `fixture_account_symbol` lookup panics here rather than letting the case pass
    // because the string it was hunting for happened to be absent.
    let venue = "hyperliquid";
    let datahub = scripted_datahub(&[venue]);
    let mut daemon = Daemon::start_with(
        venue,
        vike_secrets::fixture_account_symbol(venue)
            .unwrap_or_else(|| panic!("a {venue} account states a symbol")),
        1.0,
        Some((datahub.as_str(), SMOKE_TRADE_KEY)),
    );

    let mut banner = String::new();
    daemon.wait_stdout(STARTUP_PATIENCE, "ready banner", |line| {
        let hit = line.contains("\"kind\":\"ready\"");
        if hit {
            banner = line.to_string();
        }
        hit
    });

    assert!(
        !banner.contains(&format!("venue={venue}")),
        "the ready banner named the venue the PROFILE mounts. That is the defect this test exists \
         for: over an EMPTY credential store nothing can have armed, and the banner is supposed to \
         name what armed. Banner: {banner}"
    );
    assert!(
        banner.contains("\"mode\":\"LIVE (venue=none)\""),
        "the live gate is ON and the store is EMPTY, so the banner must say exactly that: {banner}"
    );

    // ...and the banner must AGREE with `assemble_runtime`'s own record from this same startup. Two
    // authorities, two streams, asserted against each other — the cross-check whose absence let one
    // of them print a nine-venue process as a one-venue one on the CI box.
    daemon.wait_stderr_contains(STARTUP_PATIENCE, "live_venues={}");
}

/// The words every missing-key start's log must carry: the unavailable-feeds line, the reason, and the
/// key the operator mints.
const MISSING_KEY_NEEDLES: [&str; 3] =
    ["PRICE FEEDS UNAVAILABLE", "holds no strategy-lane key", "VIKE_DATAHUB_TRADE_KEY"];

/// The credentialed-data venues' end-to-end case, as wave 2 leaves it: with NO datahub and NO strategy-lane
/// key a live-gate start does not REFUSE (it did, after the core was up: the first `subscribe_*` met the
/// missing key and ended the start): the price feeds are unavailable, the accounts that need a price are
/// NOT RUNNING with the reason, no feed is wired and the process keeps running for the rest, waiting for
/// the datahub (`feed_gate.rs`). Deterministic and network-free, so the cases built on this are NOT
/// `#[ignore]`d: they gate in CI.
///
/// [`MISSING_KEY_NEEDLES`] are the words the log must carry. The two assertions that separate "waits" from
/// the softer failures are the ready banner (the start SURVIVED) and the process still running afterwards
/// (it did not exit and leave a restart loop).
fn prove_missing_key_waits(venue: &str, tick_size: f64) {
    // NO datahub and NO strategy-lane key: the credentialed venues' prices are a stream at the gatewayhub
    // behind the datahub's lane, and a daemon that cannot dial it waits for it.
    let mut daemon = Daemon::start_with(
        venue,
        vike_secrets::fixture_account_symbol(venue)
            .unwrap_or_else(|| panic!("a {venue} account states a symbol")),
        tick_size,
        None,
    );

    // The start survives: the ready banner prints...
    daemon.wait_stdout(STARTUP_PATIENCE, "ready banner (the start survived)", |line| {
        line.contains("\"kind\":\"ready\"")
    });
    // ...with the reason in the log, in the words that name the key an operator mints...
    for needle in MISSING_KEY_NEEDLES {
        daemon.wait_stderr_contains(STARTUP_PATIENCE, needle);
    }
    // ...and the process is still running (a refusal would have exited; a crash would have closed the
    // pipes), then stops cleanly on the stdio word.
    assert!(
        daemon.child.0.try_wait().expect("try_wait").is_none(),
        "the daemon must keep running while the datahub is away; {}",
        daemon.dump()
    );
    daemon.shutdown_cleanly();
}

/// ALPACA — credentialed-data venue: the REFUSAL case, not the splice. The SANDBOX OAuth2 trio
/// that would let the data WS mount is the SAME trio `crates/bridges/alpaca/src/adapter.rs`'s
/// `VenueAdapterAlpaca` arms SANDBOX exec with (`alpaca_plan`'s doc: same loader, same tier, same
/// map — never a second env read), so a data-credentialed run of THIS default-profile smoke cannot
/// keep the exec-stays-paper property (a `data_only = true` profile can — the module doc's Venue
/// coverage section names the seam and its deterministic oanda proof). The empty store must refuse
/// per `alpaca_plan`, naming the trio. (Weekend note: moot here —
/// network-free — and the equities calendar would only ever gate a future splice case.)
#[test]
fn alpaca_live_start_with_no_strategy_lane_key_waits_for_the_datahub() {
    prove_missing_key_waits(
        "alpaca",
        0.01, // AAPL's cent grid — past the tick refusal so the CREDENTIAL refusal answers
    );
}

/// CTRADER — credentialed-data venue: the REFUSAL case, not the splice (`ctrader_plan` resolves
/// `CtraderConfig::from_vars(Demo, …)` — the exec arm's own loader and tier, so on the default
/// profile data credentials arm demo exec; the `data_only` seam is the declared exception the
/// module doc's Venue coverage section scopes). The refusal must name both halves
/// of the venue's credential story: the Spotware app registration pair and the DEMO token tier.
///
/// This venue is also WHY the shared driver asserts no-ready rather than merely non-zero exit:
/// ctrader's exec connects SYNCHRONOUSLY inside `make_engine` and a connect/auth failure DEMOTES
/// the venue to paper for the session while the daemon keeps running (`ctrader_arming`'s
/// remedy). "Mounted and demoted" prints the ready banner and an "EXEC IS NOT LIVE" disclosure;
/// "refused at the gate" exits before either. The two must never be conflated, and the driver's
/// assertion set distinguishes them structurally.
#[test]
fn ctrader_live_start_with_no_strategy_lane_key_waits_for_the_datahub() {
    prove_missing_key_waits(
        "ctrader",
        0.00001, // EURUSD's pipette grid — past the tick refusal so the credential one answers
    );
}

/// OANDA — credentialed-data venue: the REFUSAL case, not the splice (`oanda_plan` resolves
/// `load_oanda_config_from(Demo, …)` — the exec arm's own loader and tier over the one map, so
/// on the default profile data credentials arm PRACTICE exec; both feed lanes are Bearer-authed
/// against the same account, there is no keyless oanda lane at all). This venue's SPLICE is the
/// one already proven deterministically through the `data_only` seam
/// (`crates/vike-tradehub/src/tradehub_cli/tests/feed_splice.rs`); the refusal case here still gates the
/// empty-store half. The refusal must name the venue's pair. The
/// profile's `1m` maps in `vike_oanda::granularity`, so the credential refusal — not the
/// interval one — is what answers.
#[test]
fn oanda_live_start_with_no_strategy_lane_key_waits_for_the_datahub() {
    prove_missing_key_waits(
        "oanda",
        0.00001, // EURUSD's pipette grid — past the tick refusal so the credential one answers
    );
}

/// IG — credentialed-data venue: the REFUSAL case, not the splice (`ig_plan` resolves
/// `load_ig_config_from(Demo, …)` — the exec arm's own loader and tier; every Lightstreamer
/// subscription opens its own `IgSession` login, so there is no keyless IG lane). The refusal
/// must name the venue's trio. The profile's `1m` maps in `vike_ig::feed::decode::ig_scale`
/// (the deliberately-narrow STREAMING ladder), so the credential refusal — not the interval one
/// — is what answers. (Weekend note: moot here — network-free; the FX calendar would only ever
/// gate a future splice case's quote lane.)
#[test]
fn ig_live_start_with_no_strategy_lane_key_waits_for_the_datahub() {
    prove_missing_key_waits(
        "ig",
        0.00001, // the epic's pip-fraction grid — past the tick refusal so the credential one answers
    );
}
