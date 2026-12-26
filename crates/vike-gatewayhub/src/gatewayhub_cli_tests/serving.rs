//! The wire: the real server over a minimal double of the lanes, the history lanes' startup lines and the run order.

use super::*;

/// The wire hook never serves under empty keys, even if something above it let them through: the
/// server itself refuses, the process exits non-zero, and nothing is left listening.
#[test]
fn the_server_never_runs_with_empty_keys() {
    let dir = planted(&[("config", "gatewayhub_addr", "\"127.0.0.1:0\"")]);
    let exit = run_with(&vars_for(dir.path()), None, &[], |ready| {
        serve_ready(ready, HubKeys::new(Vec::new(), Vec::new()), stub_lanes())
    });
    assert_eq!(code(exit), code(ExitCode::FAILURE), "empty keys end the server at once");
}

// -- the wire: the real server over a minimal double of the lanes -------------------------------

/// The observe/control keys the loopback test signs with.
fn loopback_keys() -> HubKeys {
    HubKeys::new(b"observe-key-of-this-test".to_vec(), b"control-key-of-this-test".to_vec())
}

/// The smallest `DataLane` the server accepts: it advertises one venue and builds no client. The
/// stand-in for `DataLaneBridge` at the seam [`run_with`] offers, so the test does not depend on the
/// bridges (a default build links none) or on the crate's test kit.
struct StubData;

impl DataLane for StubData {
    fn venues(&self) -> Vec<String> {
        vec!["binance".to_string()]
    }

    fn open(
        &self,
        _venue: vike_model::Venue,
        _holder: &DataLaneHolder,
        _sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        Err("the stub lane builds no venue client".to_string())
    }
}

/// The smallest `RestLane`: it serves no fetch lane and answers every call with a refusal.
struct StubRest;

impl RestLane for StubRest {
    fn facts(&self) -> RestRosters {
        RestRosters::default()
    }

    fn fetch(
        &self,
        _scope: &ConnectionMemos,
        _what: &FetchWhat,
        _credentialed: bool,
        _context: &FetchContext,
    ) -> Result<FetchRows, SourceError> {
        Err(SourceError::Fetch("the stub lane fetches nothing".into()))
    }

    fn catalog_describe(
        &self,
        _scope: &ConnectionMemos,
        _venue: &str,
    ) -> Result<CatalogTraits, String> {
        Err("the stub lane describes nothing".to_string())
    }

    fn options(
        &self,
        _scope: &ConnectionMemos,
        _call: &OptionsCall,
    ) -> Result<OptionsReply, String> {
        Err("the stub lane serves no options".to_string())
    }

    fn open_options_feed(
        &self,
        _scope: &ConnectionMemos,
        _spec: &OptionsFeedSpec,
        _sink: Arc<dyn FeedOptionsSink>,
    ) -> Result<Box<dyn FeedOptionsHandle>, String> {
        Err("the stub lane opens no feed".to_string())
    }

    fn resolve_family(
        &self,
        _scope: &ConnectionMemos,
        _venue: &str,
        _family: &str,
        _now_ms: i64,
    ) -> Result<Vec<String>, String> {
        Err("the stub lane resolves no family".to_string())
    }

    fn credential_presence(&self, _venue: &str) -> CredentialPresence {
        CredentialPresence::NotChecked
    }
}

/// The pair, as the server takes it.
fn stub_lanes() -> ServerLanes {
    ServerLanes { data: Arc::new(StubData), rest: Arc::new(StubRest) }
}

/// For [`vike_log::capture::watched`] around the daemon thread's `run_with`: sends `tx` the address
/// the server's ready line names (`vike-gatewayhub: serving`, the line the deploy probe waits for).
///
/// The serving tests' row is `127.0.0.1:0`, so the kernel picks the port and only the server knows
/// it. A port picked by the test and released for the server to bind could be taken by another
/// test's listener in between, and the test would then dial that listener.
fn ready_line(
    tx: mpsc::Sender<String>,
) -> impl Fn(&vike_log::capture::CapturedEvent) + Send + Sync + 'static {
    move |event| {
        if event.message.starts_with("vike-gatewayhub: serving")
            && let Some(addr) = event.field("addr")
        {
            let _ = tx.send(addr.to_string());
        }
    }
}

/// How long the test waits for anything that should be quick: the daemon coming up, the stop.
/// Enormous next to the work (the server's own drain budget is five seconds) — it is the line
/// between "did it" and "hung", not a measurement.
const BOUND: Duration = Duration::from_secs(20);

/// Dial `link` as a reader until the daemon answers, or `BOUND` passes. The server binds on its own
/// thread, so the first dials can find the port closed.
fn connect_within(link: &GatewayLink, bound: Duration) -> GatewayClient {
    let deadline = Instant::now() + bound;
    loop {
        match GatewayClient::connect(link, Scope::Read) {
            Ok(client) => return client,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => panic!("the daemon never answered a handshake within {bound:?}: {e}"),
        }
    }
}

/// **`run_with` SERVES, answers a client handshake and STOPS cleanly on the stop flag.** The whole
/// chain a unit depends on, in process: the settings row picks the address, the boot and the guards
/// run, the real server binds exactly `Ready::bind` and the real client authenticates and reads the
/// status; raising the flag the boot armed (the one SIGTERM raises) ends the accept loop, drains,
/// and the process's exit status is 0 — within a bound. The lanes are the minimal local double of
/// `DataLaneBridge`/`VenueRest`.
#[test]
fn run_with_serves_answers_a_handshake_and_stops_on_the_flag() {
    let dir = planted(&[("config", "gatewayhub_addr", "\"127.0.0.1:0\"")]);
    let vars = vars_for(dir.path());

    let (flag_tx, flag_rx) = mpsc::channel();
    let (bound_tx, bound_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let daemon = std::thread::Builder::new()
        .name("gw-test-run".into())
        .spawn(move || {
            let exit = vike_log::capture::watched(ready_line(bound_tx), || {
                run_with(&vars, None, &[], move |ready| {
                    flag_tx.send(ready.stop.flag()).expect("the test is waiting for the flag");
                    serve_ready(ready, loopback_keys(), stub_lanes())
                })
            });
            done_tx.send(code(exit)).expect("the test is waiting for the exit status");
        })
        .expect("spawn the daemon thread");

    let stop = flag_rx.recv_timeout(BOUND).expect("the boot reached the wire hook");
    let addr = bound_rx.recv_timeout(BOUND).expect("the server's ready line names its address");
    let link = GatewayLink::new(addr, loopback_keys());
    let mut client = connect_within(&link, BOUND);
    let status = client.status().expect("an authenticated reader reads the status");
    assert_eq!(
        status.market_data_venues,
        ["binance"],
        "the Welcome and the status speak the lane's roster"
    );
    assert!(status.connections >= 1, "this very connection: {status:?}");
    assert!(status.budget.is_empty(), "no lane has spent against the shadow budget: {status:?}");
    drop(client);

    // A reader with no key for the scope is refused before it dials, and a WRONG key is refused by
    // the daemon: the handshake is not decoration.
    let wrong = GatewayLink::new(
        link.addr().to_string(),
        HubKeys::new(b"not-the-observe-key".to_vec(), Vec::new()),
    );
    assert!(GatewayClient::connect(&wrong, Scope::Read).is_err(), "a wrong key must not connect");

    let stopped_at = Instant::now();
    vike_boot::stop::request_stop(&stop);
    let exit = done_rx.recv_timeout(BOUND).expect("the daemon stopped within the bound");
    assert_eq!(exit, code(ExitCode::SUCCESS), "a clean stop is exit 0");
    assert!(stopped_at.elapsed() < BOUND, "stopped in {:?}", stopped_at.elapsed());
    daemon.join().expect("the daemon thread ended without a panic");
}

/// **The pair the store holds is the pair the daemon SERVES under**: the wire hook reads the node
/// keys through [`gateway_keys`] (the one read), and a client holding exactly those two values
/// authenticates at both scopes it was given a key for, while a client holding the datahub's own
/// values, or the gatewayhub's pair swapped, is refused. The other half of the datahub's
/// `client_keys` test: the same two names, read from the same table by the two ends.
#[test]
fn the_daemon_serves_under_the_keys_the_store_holds() {
    let [observe, control] = pair_names();
    let dir = planted(&[("config", "gatewayhub_addr", "\"127.0.0.1:0\"")]);
    let mut rows = other_services_keys();
    rows.push((observe, GATEWAY_OBSERVE_VALUE));
    rows.push((control, GATEWAY_CONTROL_VALUE));
    plant_hub_keys(dir.path(), &rows);
    let vars = vars_for(dir.path());

    let (flag_tx, flag_rx) = mpsc::channel();
    let (bound_tx, bound_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let daemon = std::thread::Builder::new()
        .name("gw-test-keyed".into())
        .spawn(move || {
            let exit = vike_log::capture::watched(ready_line(bound_tx), || {
                run_with(&vars, None, &[], move |ready| {
                    flag_tx.send(ready.stop.flag()).expect("the test is waiting for the flag");
                    let keys = gateway_keys(&ready.booted.store).expect("the store holds the pair");
                    serve_ready(ready, keys, stub_lanes())
                })
            });
            done_tx.send(code(exit)).expect("the test is waiting for the exit status");
        })
        .expect("spawn the daemon thread");

    let stop = flag_rx.recv_timeout(BOUND).expect("the boot reached the wire hook");
    let addr = bound_rx.recv_timeout(BOUND).expect("the server's ready line names its address");
    let pair = |observe: &str, control: &str| {
        GatewayLink::new(
            addr.clone(),
            HubKeys::new(observe.as_bytes().to_vec(), control.as_bytes().to_vec()),
        )
    };
    let link = pair(GATEWAY_OBSERVE_VALUE, GATEWAY_CONTROL_VALUE);
    drop(connect_within(&link, BOUND));
    assert!(GatewayClient::connect(&link, Scope::Write).is_ok(), "the control key signs Write");
    let swapped = pair(GATEWAY_CONTROL_VALUE, GATEWAY_OBSERVE_VALUE);
    let datahubs_own = pair(OTHER_SERVICES_VALUE, OTHER_SERVICES_VALUE);
    for (what, wrong) in [("swapped", &swapped), ("another service's value", &datahubs_own)] {
        for scope in [Scope::Read, Scope::Write] {
            assert!(
                GatewayClient::connect(wrong, scope).is_err(),
                "{what} must not connect at {scope:?}"
            );
        }
    }

    vike_boot::stop::request_stop(&stop);
    let exit = done_rx.recv_timeout(BOUND).expect("the daemon stopped within the bound");
    assert_eq!(exit, code(ExitCode::SUCCESS), "a clean stop is exit 0");
    daemon.join().expect("the daemon thread ended without a panic");
}

/// The wire binds exactly the addresses the bind guard resolved and checked — it re-checks that SAME
/// set and never resolves the row's string again. Behaviour here; the text pin below holds the shape.
#[test]
fn the_wire_binds_the_checked_addresses_and_refuses_an_exposed_one() {
    let listener = bind_ready(&["127.0.0.1:0".parse().expect("a loopback address")])
        .expect("a checked loopback address binds");
    assert!(listener.local_addr().expect("bound").ip().is_loopback());
    for exposed in ["0.0.0.0:0", "<host>:7883"] {
        let refused = bind_ready(&[exposed.parse().expect("an address")])
            .expect_err("an exposed address is refused before any bind");
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied, "{exposed}: {refused}");
    }
}

/// The wire's text: it binds `Ready::bind` and nothing re-resolves the address string there.
#[test]
fn the_wire_never_resolves_the_address_string_again() {
    let source = include_str!("../gatewayhub_cli/wire.rs");
    let code: String =
        source.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    assert!(code.contains("bind_ready(&ready.bind)"), "the listener is bound from `Ready::bind`");
    for resolver in ["bind_loopback(", "to_socket_addrs", "gatewayhub_addr"] {
        assert!(!code.contains(resolver), "the wire must not touch the row's string: {resolver}");
    }
}

/// A boot over `dir` (`None`: no settings directory) holding nothing but the credential store handle.
fn booted_over(dir: Option<&Path>) -> vike_boot::Booted {
    vike_boot::Booted {
        settings: vike_config::Settings::default(),
        settings_dir: dir.map(Path::to_path_buf),
        settings_dir_override: None,
        state_dir: None,
        store: vike_secrets::CredentialStore::open(
            dir.map(vike_secrets::StoreLocation::new),
            vike_secrets::CredentialScope::Full,
        ),
        credentials: None,
        log_home: None,
        identity_line: String::new(),
        boot_lines: Vec::new(),
        inherited_descriptors_marked: 0,
        device_key: None,
        fence: vike_boot::fence::FenceState::NotDeclared("a test's boot"),
    }
}

/// The history lanes' startup lines a boot over `booted` logs, as `<LEVEL> <lane state>` (the line up to
/// its first dash), in the order logged, and every captured line.
fn history_lane_lines(booted: &vike_boot::Booted) -> (Vec<String>, Vec<String>) {
    let ((), lines) = vike_bridge_core::credential_fixture::under_capture(|| {
        super::wire::announce_credentialed_lanes(booted, &BTreeMap::new());
    });
    let states = lines
        .iter()
        .filter(|l| l.contains(" history lane: "))
        .map(|l| {
            let (level, rest) =
                l.split_once(" message=vike-gatewayhub: ").expect("the daemon's own prefix");
            format!("{level} {}", rest.split(" — ").next().unwrap_or(rest))
        })
        .collect();
    (states, lines)
}

/// **The startup says whether each credentialed history lane is armed, in the registry's order (oanda,
/// ig, ctrader), and only a store that will not read earns a `warn`**: no settings directory and an empty
/// store are `not armed` at `info`, an unreadable store is `UNKNOWN` at `warn` for all three, and the
/// practice token stored arms OANDA's alone. No line carries a value.
#[test]
fn the_history_lanes_startup_lines_name_each_lane_in_order_and_warn_only_when_unknown() {
    use vike_bridge_core::credential_fixture::{plant_unreadable_store, write_store};
    use vike_oanda::test_support::practice_account::{every_value, full_store_rows};

    let not_armed = [
        "INFO oanda history lane: not armed",
        "INFO ig history lane: not armed",
        "INFO ctrader history lane: not armed",
    ];
    assert_eq!(history_lane_lines(&booted_over(None)).0, not_armed);

    let empty = tempfile::tempdir().expect("a temp dir");
    write_store(empty.path(), &[]);
    assert_eq!(history_lane_lines(&booted_over(Some(empty.path()))).0, not_armed);

    let unreadable = tempfile::tempdir().expect("a temp dir");
    plant_unreadable_store(unreadable.path());
    assert_eq!(
        history_lane_lines(&booted_over(Some(unreadable.path()))).0,
        [
            "WARN oanda history lane: UNKNOWN",
            "WARN ig history lane: UNKNOWN",
            "WARN ctrader history lane: UNKNOWN",
        ]
    );

    let practice = tempfile::tempdir().expect("a temp dir");
    write_store(practice.path(), &full_store_rows());
    let (states, lines) = history_lane_lines(&booted_over(Some(practice.path())));
    assert_eq!(
        states,
        [
            "INFO oanda history lane: ARMED",
            "INFO ig history lane: not armed",
            "INFO ctrader history lane: not armed",
        ]
    );
    for value in every_value() {
        assert!(!lines.iter().any(|l| l.contains(&value)), "a value reached the log: {lines:?}");
    }
}

/// The wire's text: the production trade lane is given a FRESH read of the account rows (the supervised
/// IBKR link's predicate re-reads them before every reconnect attempt; without it the lane answers from the
/// snapshot it started with and an `active = 0` flip would never be seen).
#[cfg(feature = "trade")]
#[test]
fn the_production_trade_lane_is_given_a_fresh_account_read() {
    let source = include_str!("../gatewayhub_cli/wire.rs");
    let code: String =
        source.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    assert!(
        code.contains(".with_account_rows(account_rows("),
        "`trade_setup` builds the lane without the fresh account read"
    );
    let reader = code.split("fn account_rows(").nth(1).expect("the rows reader exists");
    assert!(
        reader.contains("store.accounts()"),
        "`account_rows` must read the store each call, not capture a snapshot"
    );
}

// -- the status verb's budget rows --------------------------------------------------------------

/// The shadow ledger reaches the status report as two rows per line, one per pool, keyed by the
/// ledger's own venue, host and scope words; an empty ledger is no rows.
#[test]
fn the_budget_snapshot_becomes_two_counter_rows_per_line() {
    let t0 = Instant::now();
    let budget = crate::budget::ledger::Budget::new();
    assert!(budget_counters(&budget.snapshot(t0)).is_empty(), "nothing spent, nothing reported");

    // binance perp history: a soft limit of 2000 a minute, so a 20% reserve and an 80% pool.
    budget.spend(
        "binance",
        VenueRateLimitsMarket::Perp,
        BudgetCeilingAxis::History,
        BudgetClass::Bulk,
        100,
        t0,
    );
    let rows = budget_counters(&budget.snapshot(t0));
    assert_eq!(rows.len(), 2, "{rows:?}");
    let (order, shared) = (&rows[0], &rows[1]);
    assert_eq!((order.class.as_str(), shared.class.as_str()), ("order", "shared"));
    for row in &rows {
        assert_eq!(
            (row.venue.word(), row.host.as_str(), row.scope.as_str()),
            ("binance", "perp", "ip")
        );
        assert_eq!(row.window_ms, 60_000);
    }
    assert_eq!((order.used, shared.used), (0, 100), "a bulk request draws the shared pool");
    assert_eq!(order.cap + shared.cap, 2_000, "the two pools are the whole admitted ceiling");
    assert_eq!((order.would_throttle, shared.would_throttle), (0, 0));

    // An over-spend is DISCLOSED, on the pool that was over, and still counted: shadow refuses nothing.
    budget.spend(
        "binance",
        VenueRateLimitsMarket::Perp,
        BudgetCeilingAxis::History,
        BudgetClass::Bulk,
        5_000,
        t0,
    );
    let rows = budget_counters(&budget.snapshot(t0));
    assert_eq!(rows[0].would_throttle, 0);
    assert!(rows[1].would_throttle >= 1, "the over-spend rides the shared row: {rows:?}");
    assert_eq!(rows[1].used, 5_100, "…and was counted in full");
}

// -- the run order, in text ---------------------------------------------------------------------

/// `run_with`'s body with whole-line comments removed — the code the order test reads.
fn run_with_code() -> String {
    let source = include_str!("../gatewayhub_cli.rs");
    let from = source.find("pub fn run_with(").expect("run_with is in this file");
    let body = &source[from..];
    let end = body.find("\n}\n").expect("run_with ends at a column-0 brace");
    body[..end].lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

/// THE ORDER, pinned in text so the wire PR that edits this file cannot reorder it unnoticed:
/// argv, then the stop handlers, then the boot, the log subscriber, the egress declaration, the
/// bind guard, and only then the wire. (`crates/vike-ops/tests/venues/polymarket_egress_declared_gate.rs`
/// is the cross-crate form of the egress half once the bridge is linked.)
#[test]
fn the_phases_run_in_the_documented_order() {
    let body = run_with_code();
    let phases = [
        "short_circuit(args)",
        "stop::install_handlers(",
        "boot_root(vars, cwd)",
        "vike_log::init(",
        "load_venue_settings",
        "declare_polymarket_egress(",
        "declare_project_state_dir(",
        "check_bind(&addr)",
        "wire(Ready",
    ];
    let mut at = 0;
    for phase in phases {
        let found = body[at..]
            .find(phase)
            .unwrap_or_else(|| panic!("`{phase}` is missing, or stands above the phase before it"));
        at += found + phase.len();
    }
    // The egress declaration is a STATEMENT of the root's own body, at depth zero — not under an
    // `if` or a `match` that runs on some paths only.
    let line = body
        .lines()
        .find(|l| l.contains("declare_polymarket_egress("))
        .expect("the declaration call");
    assert!(
        line.starts_with("    declare_polymarket_egress("),
        "the declaration must stand in the function's own body, unconditionally: {line:?}"
    );
    // …and it is compiled exactly where the bridge is linked: the line above it is the `#[cfg]`
    // naming the features that link it, `data` and `polymarket` (the gate compares that against the manifest).
    let lines: Vec<&str> = body.lines().collect();
    let at = lines.iter().position(|l| *l == line).expect("the declaration line");
    assert_eq!(lines[at - 1].trim(), "#[cfg(any(feature = \"data\", feature = \"polymarket\"))]");
}

/// `run` plugs the real wire in with ONE argument and re-spells no phase.
#[test]
fn run_is_run_with_over_the_real_wire() {
    let source = include_str!("../gatewayhub_cli.rs");
    let from = source.find("pub fn run(").expect("run is in this file");
    let body = &source[from..];
    let body = &body[..body.find("\n}\n").expect("run ends at a column-0 brace")];
    assert!(body.contains("run_with(vars, cwd, args, wire::serve_wire)"), "{body}");
    assert!(
        !body.contains("boot_root") && !body.contains("short_circuit"),
        "no phase is spelled in `run`: {body}"
    );
}

/// A store holding the PAIR and no `Trade` key arms no trade scope: absence of the key is the switch.
#[test]
fn a_store_without_the_trade_key_arms_no_trade_scope() {
    let [observe, control] = pair_names();
    let dir = planted(&[]);
    plant_hub_keys(
        dir.path(),
        &[(observe, GATEWAY_OBSERVE_VALUE), (control, GATEWAY_CONTROL_VALUE)],
    );
    let keys = gateway_keys(&store_at(dir.path())).expect("the pair is provisioned");
    assert!(keys.has(Scope::Read) && keys.has(Scope::Write), "{keys:?}");
    assert!(!keys.has(Scope::Trade), "{keys:?}");
}

/// **The PRODUCTION wire hook serves the real trade lane (W9b).** `serve_wire` itself — `gateway_keys` (which
/// arms `Scope::Trade` from the store's `[7]` key), the production lanes, `trade_setup` (`TradeLaneBridge` over the
/// gatewayhub's registry, the resolved flags, the account directory and the venue settings) and
/// `serve_ready_with_trade` — runs under the real `run_with` boot, and a client holding the trade key reads the lane's arming table over the
/// wire: every roster venue's facts from the REAL registry (the default build carries ibkr, fxcm and
/// polymarket `FeatureAbsent`), and no account RUNNING, because the store holds no account row.
#[cfg(all(feature = "data", feature = "trade"))]
#[test]
fn the_production_trade_wiring_serves_the_real_lane() {
    fn a_wednesday() -> i64 {
        vike_model::time::parse_utc_timestamp_ms("2026-11-11T12:00:00Z").expect("an instant")
    }
    let [observe, control] = pair_names();
    let trade = vike_venues::credential_keys::gatewayhub_trade_key();
    let dir = planted(&[("config", "gatewayhub_addr", "\"127.0.0.1:0\"")]);
    plant_hub_keys(
        dir.path(),
        &[
            (observe, GATEWAY_OBSERVE_VALUE),
            (control, GATEWAY_CONTROL_VALUE),
            (trade, "the-trade-key-of-this-test"),
        ],
    );
    let vars = vars_for(dir.path());

    let (flag_tx, flag_rx) = mpsc::channel();
    let (bound_tx, bound_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let daemon = std::thread::Builder::new()
        .name("gw-test-trade".into())
        .spawn(move || {
            let exit = vike_log::capture::watched(ready_line(bound_tx), || {
                run_with(&vars, None, &[], move |ready| {
                    flag_tx.send(ready.stop.flag()).expect("the test is waiting for the flag");
                    // The PRODUCTION hook itself: keys from the store, the real lanes, and the trade lane mounted
                    // because the store holds the trade key. Its FX login gate on a fixed Wednesday, never the wall
                    // clock, so the test answers the same on any day it runs.
                    super::wire::serve_wire_on(ready, a_wednesday)
                })
            });
            done_tx.send(code(exit)).expect("the test is waiting for the exit status");
        })
        .expect("spawn the daemon thread");

    let stop = flag_rx.recv_timeout(BOUND).expect("the boot reached the wire hook");
    let addr = bound_rx.recv_timeout(BOUND).expect("the server's ready line names its address");
    let link = GatewayLink::new(
        addr,
        HubKeys::new(
            GATEWAY_OBSERVE_VALUE.as_bytes().to_vec(),
            GATEWAY_CONTROL_VALUE.as_bytes().to_vec(),
        )
        .with_trade(b"the-trade-key-of-this-test".to_vec()),
    );
    // The server binds on its own thread: retry the first dials like `connect_within`.
    let deadline = Instant::now() + BOUND;
    let table = loop {
        match vike_gatewayhub_client::trade::rpc::arming_table(&link) {
            Ok(table) => break table,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => panic!("the trade surface never answered: {e}"),
        }
    };
    assert_eq!(
        table.properties.len(),
        vike_model::VENUES.len(),
        "every roster venue has its facts"
    );
    assert!(
        table
            .properties
            .iter()
            .any(|(venue, facts)| *venue == vike_model::Venue::Binance && facts.adapter_present),
        "binance is a real adapter here"
    );
    // The wire's reconnect-trigger fact is each venue's connection row (`nudges_reconcile`), as the bridges' flags said.
    let mut triggered: Vec<&str> = table
        .properties
        .iter()
        .filter(|(_, facts)| facts.takes_reconcile_trigger)
        .map(|(venue, _)| venue.word())
        .collect();
    triggered.sort_unstable();
    assert_eq!(triggered, ["binance", "bybit", "hyperliquid", "okx"]);
    assert!(
        table.rows.iter().all(|r| r.effective.is_none()
            && r.block_word
                == vike_model::ArmingBlockWire::Known(vike_model::ArmingBlock::NoAccountRow)),
        "the store holds no account row, so no account runs: {:?}",
        table.rows
    );

    vike_boot::stop::request_stop(&stop);
    let exit = done_rx.recv_timeout(BOUND).expect("the daemon stopped within the bound");
    assert_eq!(exit, code(ExitCode::SUCCESS), "a clean stop is exit 0");
    daemon.join().expect("the daemon thread ended without a panic");
}
