//! The backtesthub half of ruling 7's split: `vike-backend backtesthub --addr` serves the compute
//! verbs and refuses every DATA verb by name, keeping the connection (and every RETIRED verb an older Studio still
//! sends, the research-cloud plan's row 5.4).
//!
//! `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` §0 requires BOTH
//! directions to be tested. The other half — the data daemon refusing a backtest verb — is
//! `crates/vike-datahub/tests/default_build/plane_split.rs`, and the two are deliberate mirror images: one helper
//! (`vike_hub_protocol::plane`'s `wrong_plane_message`) writes both texts, so a change to one
//! refusal cannot leave the other behind.
//!
//! It also carries the round-trips that used to live in `vike-datahub`'s `roundtrip.rs` and moved
//! here with the verbs: `RunBacktest` over the wire, the invalid-profile refusal, the
//! `list_strategies` roster, and the profile-shaped sweep on a store-less build.
//!
//! Hermetic: an ephemeral `127.0.0.1:0` listener over `HistoryStoreMemory`, no prod store, no network.

use std::assert_matches;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

use vike_backtesthub::backtesthub_server::{StudyDirs, serve_authed};
use vike_backtesthub::test_support::{spawn_server, spawn_server_holding};
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::{
    FEATURE_RUN_FILES, FEATURE_SEARCH_METHOD, FEATURE_STRATEGY_FILES, FEATURE_STUDY,
    FEATURE_STUDY_FILES, Request, Response, SearchSelectionWire, StrategyFileBuildWire,
    StudyRunRequestWire,
};
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT;
use vike_hub_protocol::plane::Plane;
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;
use vike_model::StoreKindId;
use vike_model::Venue;

/// A minimal, valid bar-mode profile. Over an empty `HistoryStoreMemory` its run is refused (the series holds
/// no bar in the window, `profile.data.series.no_bars_in_window`); over [`spawn_server_with_a_bar`]'s store it
/// runs one bar — enough to exercise the full request → engine → report → response path.
///
/// ⚠ Moved here from `crates/vike-datahub/tests/default_build/roundtrip.rs` with the verbs that consume it.
const MINIMAL_BAR_PROFILE: &str = r#"
[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = { order_units = 1.0 }
symbol = "BTCUSDT"
"#;

/// A loopback backtesthub over a store holding one `1d` bar of [`MINIMAL_BAR_PROFILE`]'s series inside its
/// window, for a test that needs the run's report.
fn spawn_server_with_a_bar() -> SocketAddr {
    let day = BarInterval::Time { count: 1, unit: vike_marketdata::interval::TimeUnit::Day };
    let bar = vike_marketdata::Bar::ohlcv(0, 100.0, 100.0, 100.0, 100.0, 1.0);
    let binance = SeriesOrigin::venue(Venue::Binance);
    spawn_server_holding(binance, "BTCUSDT", day, &[bar], vike_strategy_lab::stand_in)
}

/// Every DATA verb, with a payload the data daemon would accept — so what is proved is the refusal,
/// not a decode failure that would look the same from outside.
fn data_requests() -> Vec<vike_datahub_client::proto::Request> {
    use vike_data::SeriesId;
    use vike_data::store::removal::SeriesSelector;
    use vike_datahub_client::proto::Request;
    vec![
        Request::LoadBars {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1h".into(),
            start: None,
            end: None,
            limit: None,
            source: None,
            columns: None,
            resample_to: None,
            market: None,
        },
        Request::ScanQuotes {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            source: None,
            columns: None,
            market: None,
        },
        Request::ScanTrades {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
            market: None,
        },
        Request::PropertiesAsOf { venue: "binance".into(), symbol: "BTCUSDT".into(), timestamp: 0 },
        // A trade-count run's first ordinal (decision 0315): a store read like its neighbours.
        Request::TradeOrdinal { venue: "binance".into(), symbol: "BTCUSDT.P".into(), at: 0 },
        // The SIX tick-level and research reads `docs/decisions/0084` added to the data plane. They
        // belong here for the same reason their neighbours do: this daemon holds the COMPUTE store
        // handle, so it must refuse them BY NAME rather than answer from the wrong store.
        Request::ScanBookUpdates {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
            market: None,
        },
        Request::ScanDepth {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        // ⚠ `asset`, not `symbol` — this verb's middle field is the family's odd one out.
        Request::ScanCohort {
            venue: "binance".into(),
            asset: "BTC".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanPerpMetrics {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanEquity {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanExecFills {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
            quote_rates: false,
        },
        Request::ScanExecOrders {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ListSeries,
        Request::Inventory,
        Request::SeriesGaps {
            id: SeriesId::per_symbol(
                StoreKindId::Bar,
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::from_word("1h"),
            ),
        },
        // 0084's seventh verb: the data plane's, so this daemon refuses it by name like the rest.
        Request::SeriesFacts {
            id: SeriesId::per_symbol(
                StoreKindId::Bar,
                SeriesOrigin::venue(Venue::Binance),
                "BTCUSDT",
                BarInterval::from_word("1h"),
            ),
        },
        Request::Coverage,
        Request::Backfill {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1h".into(),
            start: 0,
            end: 1,
            market: None,
        },
        Request::DeleteSeries {
            selector: SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance)),
            produced_by: Some("klines:".to_string()),
            dry_run: true,
        },
        // The archive import: the data daemon's store and the data daemon's imports directory, so
        // this daemon must refuse it by name rather than look for files of its own.
        Request::ImportArchive(vike_datahub_client::archive::ImportSpec {
            format: "dukascopy-bi5".to_string(),
            dataset: "EURUSD".to_string(),
            from_day: None,
            to_day: None,
            bars: vec!["1m".to_string()],
            dry_run: true,
            verify: false,
            replace_holed: false,
            target: None,
        }),
        // The data daemon's registry of RUNNING backfills — listed and stopped there, and refused
        // here by name: this daemon runs no backfill.
        Request::ListBackfills,
        Request::CancelBackfill {
            venue: "oanda".into(),
            symbol: "EUR_USD".into(),
            interval: "5s".into(),
        },
        // The history-channels read — its overlay is the data daemon's own, so it is refused here
        // by name like the rest (`docs/decisions/0102`).
        Request::HistoryChannels,
        // ...and the data daemon's lanes, each refused by name: it holds the collector table, the
        // venue egress, the provider caches and the broker, and this daemon holds none of them.
        Request::SeedSeries {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1h".into(),
            class: None,
        },
        Request::VenueCatalog { venue: "binance".into() },
        Request::OptionsChain {
            venue: "deribit".into(),
            underlying: "BTC".into(),
            expiries: Vec::new(),
        },
        Request::NewsFeed { if_generation: None },
        Request::EconomicCalendar { if_generation: None },
        Request::EquityCalendar { week_start: "2026-10-12".into(), if_generation: None },
        Request::MarketDataSubscribe { specs: Vec::new() },
        Request::MarketDataUpdate {
            session: vike_datahub_client::market::MarketDataSessionId(7),
            add: Vec::new(),
            remove: Vec::new(),
        },
        Request::StrategyOpen { venue: "binance".into(), network: None },
        Request::GatewayStatus,
        Request::GatewayLinks { since_ms: 0, route: None, venue: None },
        Request::StrategyFundingHistory {
            venue: "binance".into(),
            symbol: "BTCUSDT.P".into(),
            start: 0,
            end: 1,
        },
        // The lane's second store read (an input's bars, decision 0271): the data daemon's store.
        Request::StrategyInputBars {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1h".into(),
            source: None,
            start: 0,
            end: 1,
            columns: None,
        },
        // ...and a paper account's symbol facts (decision 0285's amendment of 2026-11-16): the data daemon's store.
        Request::StrategySymbolFacts { venue: "polymarket".into(), symbol: "1".into() },
        // A user's CSV upload writes the data daemon's store (decision 0272), so it is refused here by
        // name like every other store verb.
        Request::CsvUpload(vike_datahub_client::upload::CsvUploadSpec {
            target: vike_datahub_client::archive::ImportTarget {
                venue: "user".into(),
                symbol: "USDT-USD".into(),
                interval: "1d".into(),
                label: "coinbase".into(),
                file_format: vike_data::csv_bars::CsvBarsFormatWords::default(),
                columns: None,
                sparse: false,
                allow_coarse_grid: false,
            },
            bytes: 10,
            dry_run: true,
            head: false,
        }),
        Request::CsvUploadChunk { text: "ts,close\n".into() },
        Request::CsvUploadEnd,
        // The options listing's refresh: its refusal line is appended to the frozen file, the lines
        // above it unmoved, and the symbol-set and instrument-list verbs after it the same way.
        Request::OptionsRefresh { venue: "deribit".into() },
        Request::SymbolSets,
        Request::SetSymbolSet {
            set: vike_data::datasets::SymbolSet {
                name: "Crypto Majors".into(),
                symbols: vec!["BTCUSDT".into(), "ETHUSDT".into()],
                provider: "binance".into(),
                interval: "1m".into(),
                benchmark: String::new(),
                user: true,
            },
        },
        Request::DeleteSymbolSet { name: "Crypto Majors".into() },
        Request::InstrumentLists,
        Request::RefreshInstrumentLists { venue: Some("binance".into()) },
        Request::OperatorInstruments {
            venue: "ig".into(),
            add: vec!["EURUSD".into()],
            remove: Vec::new(),
            stated: None,
        },
        // The archive DOWNLOAD (DATA-S3): the data daemon's bucket client and imports folder, refused here by name.
        Request::FetchArchive(vike_datahub_client::archive_fetch::FetchSpec {
            format: "dukascopy-bi5".to_string(),
            dataset: "EURUSD".to_string(),
            from_day: 0,
            to_day: 0,
            go: false,
            concurrency: 8,
        }),
        // The relay of an operator's credential change to the gatewayhub (decision 0287): the data daemon holds the
        // gatewayhub link, refused here by name.
        Request::CredentialsChanged { account: 7 },
        // The text history's point-in-time read: the data daemon holds the store, refused here by name.
        Request::ScanTexts {
            text_kind: "news".into(),
            collector: "rss".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        // The option-chain read a study asks (`HistoryStoreDatahub::scan_chain`): the data daemon's store.
        Request::ScanChain {
            venue: "binance".into(),
            underlying: "BTCUSDT".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        // The two SEC table reads: the data daemon holds the store, refused here by name.
        Request::ScanFinancialFacts {
            venue: "sec".into(),
            symbol: "0000320193".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanInstitutionalHoldings {
            venue: "sec".into(),
            symbol: "0001067983".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        // Its scores, the same way.
        Request::ScanTextScores {
            text_kind: "news".into(),
            model_name: "finbert".into(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        // The strategy lane's third store read (the published forecasts, book W9): the data daemon's store.
        Request::StrategyForecasts {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: 0,
            end: 1,
            columns: None,
        },
        // ...and the same forecasts on the data plane's Observe key (a study's point-in-time read).
        Request::ScanForecasts {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: None,
            end: Some(1),
            limit: None,
            columns: None,
        },
        // The strategy lane's perp-metrics read (decision 0328, verdict 4): the data daemon's store.
        Request::StrategyPerpMetrics {
            venue: "binance".into(),
            symbol: "BTCUSDT.P".into(),
            start: 0,
            end: 1,
        },
        // The open split warnings: the data daemon's split watch and settings store, refused here by name.
        Request::SplitWarnings,
        // The live tokens of the families the data daemon's recorder records: its memory, refused here by name.
        Request::LiveFamilyTokens,
        // The Tearsheet's execution-history catalog of one window: the data daemon's inventory, refused here by name.
        Request::ExecutionSeries { venue: None, symbol: None, start: Some(0), end: Some(1) },
        // A bar range's stamped days: the data daemon's manifests, refused here by name.
        Request::SeriesDays {
            venue: "binance".into(),
            source: None,
            symbol: "BTCUSDT".into(),
            interval: Some("1h".into()),
            start: Some(0),
            end: Some(1),
            kind: None,
        },
        // The execution stream's open and its status read: the data daemon's store and cursors, refused here by name.
        Request::ExecutionStreamOpen {
            journal_id: "0123456789abcdef0123456789abcdef".into(),
            tradehub: "prod".into(),
            oldest_sequence: 1,
            head_sequence: 9,
        },
        Request::ExecutionStreams,
        // The accounts' position snapshots: the data daemon's settings store, refused here by name.
        Request::ExecutionAccountPositions { at_or_before_ms: 1 },
        // The kept lists of named venues: the data daemon's files, refused here by name.
        Request::InstrumentListsOfVenues { venues: vec!["binance".into()] },
        // ...and their binary, stamped rows.
        Request::KeptRowsOfVenues {
            venues: vec!["binance".into()],
            known: Default::default(),
            names: Default::default(),
        },
        // A trade-history export's import: the data daemon's store, refused here by name.
        Request::ImportExecFills {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            export: "[]".into(),
        },
        // The inventory of named kinds and venues: its frozen line is APPENDED, so every older one keeps its place.
        Request::InventoryOf {
            kinds: vec![StoreKindId::Bar],
            venues: vec![SeriesOrigin::venue(Venue::Binance)],
        },
        // One symbol's properties records over a range: appended the same way.
        Request::ScanProperties {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            start: Some(0),
            end: Some(1),
        },
    ]
}

/// The bytes this daemon answers each data verb with, one line per [`data_requests`] row.
const FROZEN_REFUSALS: &str = "fixtures/datahub_wire/v7_wrong_plane_refusals_at_backtesthub.jsonl";

/// ⚠ **The refusal's EXACT BYTES, frozen before the data protocol left this daemon's enum.** A client
/// that dialled the wrong hub reads this sentence, so a refactor that loses it (a parse failure, a
/// dropped socket, a hang) reddens here rather than on an operator's screen.
#[test]
fn the_refusal_bytes_of_every_data_verb_are_frozen() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut stream = TcpStream::connect(addr).expect("connect");
    let actual: Vec<String> = data_requests()
        .iter()
        .map(|request| {
            write_frame(&mut stream, request).expect("write");
            let body = vike_hub_protocol::frame::read_frame_raw(&mut stream)
                .expect("answered, never dropped");
            String::from_utf8(body).expect("a frame body is UTF-8 JSON")
        })
        .collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let golden = std::fs::read_to_string(root.join(FROZEN_REFUSALS)).unwrap_or_default();
    let golden: Vec<&str> = golden.lines().collect();
    assert_eq!(
        actual,
        golden,
        "{FROZEN_REFUSALS} is frozen; fix the daemon, not the file.\nTHIS BUILD ANSWERS:\n{}\n",
        actual.join("\n")
    );
}

fn spawn_keyed() -> (SocketAddr, vike_hub_protocol::auth::HubKeys) {
    let keys = || {
        vike_hub_protocol::auth::HubKeys::new(
            b"observe-placeholder".to_vec(),
            b"control-placeholder".to_vec(),
        )
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let served = keys();
    thread::spawn(move || {
        let _ = serve_authed(
            listener,
            store,
            StudyDirs::working_directory(),
            Some(served),
            SERVER_IDLE_READ_TIMEOUT,
        );
    });
    (addr, keys())
}

/// Before `Hello` on a KEYED daemon a data verb is an unauthenticated verb like any other: the same
/// words, whichever plane it belongs to, and the socket closes.
#[test]
fn a_data_verb_before_hello_on_a_keyed_daemon_is_told_to_say_hello_first() {
    let (addr, _keys) = spawn_keyed();
    for request in data_requests() {
        let mut stream = TcpStream::connect(addr).expect("connect");
        write_frame(&mut stream, &request).expect("write");
        assert_matches!(
            read_frame::<_, HandshakeReply>(&mut stream),
            Ok(HandshakeReply::AuthDenied { reason }) if reason == "not authenticated: expected Hello first"
        );
    }
}

/// ⚠ THE PLANE IS ASKED BEFORE THE SCOPE: a read-scope connection sending a verb this daemon does not
/// serve is told the address it wants, not that it needs a bigger key.
#[test]
fn a_data_verb_on_a_read_scope_connection_is_told_the_address_not_a_scope() {
    use vike_hub_protocol::auth::{BACKTESTHUB_DOMAIN, Scope, sign};

    let (addr, keys) = spawn_keyed();
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(
        &mut stream,
        &HandshakeFrame::Hello { proto_version: vike_backtesthub_client::proto::PROTO_VERSION },
    )
    .expect("hello");
    let nonce = match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
        HandshakeReply::Welcome { nonce, .. } => {
            nonce.expect("a keyed daemon's Welcome carries a nonce")
        }
        other => panic!("expected Welcome, got {other:?}"),
    };
    let mac = sign(
        BACKTESTHUB_DOMAIN,
        keys.key_for(Scope::Read),
        &nonce,
        vike_backtesthub_client::proto::PROTO_VERSION,
        Scope::Read,
    );
    write_frame(&mut stream, &HandshakeFrame::Auth { scope: Scope::Read, mac }).expect("auth");
    assert_matches!(
        read_frame::<_, HandshakeReply>(&mut stream),
        Ok(HandshakeReply::AuthOk { .. })
    );
    for request in data_requests() {
        let kind = vike_datahub_client::proto::request_kind(&request);
        write_frame(&mut stream, &request).expect("write");
        match read_frame::<_, Response>(&mut stream).expect("the connection survives") {
            Response::Error(msg) => {
                assert!(msg.starts_with(&format!("{kind} is a Data-plane verb")), "{msg}");
                assert!(!msg.contains("scope"), "not a scope question: {msg}");
            }
            other => panic!("{kind} must be refused by plane, got {other:?}"),
        }
    }
}

/// The sample set IS the data plane — no more, no less, so a new data verb reddens this file until
/// its author adds a sample.
#[test]
fn every_data_verb_is_covered() {
    let mut samples: Vec<&str> =
        data_requests().iter().map(vike_datahub_client::proto::request_kind).collect();
    samples.sort_unstable();
    let mut roster = Plane::Data.verbs().to_vec();
    roster.sort_unstable();
    assert_eq!(samples, roster);
}

/// ⚠ THE MIRROR REFUSAL: every DATA verb answers `Response::Error` naming the daemon that serves it,
/// and the CONNECTION SURVIVES. EVERY sample on ONE connection, which is what makes the survival
/// claim mean anything.
///
/// ⚠ This said "all ten" until `docs/decisions/0084` added six verbs at once. A count in prose is
/// the thing this tree has watched rot most often, and the number bought nothing the loop below
/// does not already state — it drives whatever `data_requests` holds, so the claim is exactly as
/// wide as that set and cannot disagree with it.
#[test]
fn a_data_verb_is_refused_by_name_and_the_connection_survives() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    for request in data_requests() {
        let kind = vike_datahub_client::proto::request_kind(&request);
        write_frame(&mut stream, &request).expect("write");
        let response: Response = read_frame(&mut stream).expect("the connection must survive");
        match response {
            Response::Error(msg) => {
                assert!(msg.contains(kind), "the refusal names the verb: {msg}");
                assert!(
                    msg.contains("vike-backend datahub"),
                    "the refusal names the daemon that DOES serve it: {msg}"
                );
                assert!(
                    msg.contains("config.datahub_addr"),
                    "the refusal names the settings key the client dialled from: {msg}"
                );
            }
            other => panic!("{kind} must be refused, not served: {other:?}"),
        }
    }
    write_frame(&mut stream, &Request::Ping).expect("write ping");
    assert_matches!(read_frame::<_, Response>(&mut stream), Ok(Response::Pong));
}

/// `RunBacktest` round-trips and the accept loop survives it — the test that used to prove this
/// against `vike-datahub`, now against the daemon that actually runs the engine.
#[test]
fn run_backtest_round_trips_and_server_survives() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut client = BacktesthubClient::connect(addr).expect("connect");
    client.ping().expect("ping");

    // Over an empty store the run returns either a Report (JSON text) or a clean server-side Error
    // — BOTH well-formed Responses. The point: no hang and no panic that kills the loop.
    match client.run_backtest(MINIMAL_BAR_PROFILE) {
        Ok(json) => {
            let v: serde_json::Value =
                serde_json::from_str(&json).expect("report must be valid JSON");
            assert!(v.is_object(), "report JSON must be an object");
        }
        Err(msg) => {
            assert!(!msg.to_string().is_empty(), "a server-side error must carry a message")
        }
    }

    let mut client2 = BacktesthubClient::connect(addr).expect("reconnect");
    client2.ping().expect("server still serving after a backtest request");
}

/// `MINIMAL_BAR_PROFILE` with an `[exchange.resolution]` table carrying `resolution`, plus `extra`.
fn resolution_profile(resolution: &str, extra: &str) -> String {
    format!(
        "{MINIMAL_BAR_PROFILE}\n[exchange.resolution]\nkind = \"binary_outcome\"\n{resolution}\n\
         {extra}\n"
    )
}

/// ⚠ **A profile that arrives over the wire may not make the daemon open a file**, on any of the
/// three verbs a wire profile reaches: `[exchange.resolution] path` has no profile directory to resolve
/// against there, so it would name anything on the daemon's box, and the `{path}: {error}` answer
/// would say whether it exists. So a file that exists and one that does not get ONE answer.
///
/// ⚠ Regular files only, on purpose: on a daemon without this refusal a device here would be read
/// to the end, on whichever box runs the test.
#[test]
fn a_wire_profile_may_not_name_a_resolution_file_on_any_verb() {
    let dir = tempfile::tempdir().expect("temp dir");
    let real = dir.path().join("winners.csv");
    std::fs::write(&real, "btc-updown-5m-1775001600,0\n").expect("a real winners file");
    let missing = dir.path().join("no-such.csv");
    let path_line = |p: &std::path::Path| format!("path = {:?}", p.display().to_string());

    let mut client =
        BacktesthubClient::connect(spawn_server(vike_strategy_lab::stand_in)).expect("connect");
    let mut ask = |verb: &str, toml: &str| match verb {
        "run_backtest" => client.run_backtest(toml),
        "run_sweep" => client.run_paramscan_profile(toml, None, None),
        "run_walk_forward" => client.run_walkforward_profile(toml),
        other => panic!("not a verb: {other}"),
    };
    for (verb, extra) in [
        ("run_backtest", ""),
        ("run_sweep", "[paramscan]\nsize.order_units = [1.0, 2.0]\n"),
        ("run_walk_forward", "[walkforward]\nn_splits = 2\n"),
    ] {
        let there = ask(verb, &resolution_profile(&path_line(&real), extra))
            .expect_err("a file that exists is refused")
            .to_string();
        let absent = ask(verb, &resolution_profile(&path_line(&missing), extra))
            .expect_err("a file that does not exist is refused")
            .to_string();
        assert_eq!(there, absent, "{verb}: the answer says whether the file exists");
        assert!(there.contains("[exchange.resolution] path"), "{verb} names the key: {there}");
        assert!(there.contains("[exchange.resolution.winners]"), "{verb} says what to do: {there}");
        assert!(there.contains("--local"), "{verb} says what to do: {there}");
    }
}

/// ⚠ **`data.file` is a file on the daemon's box too** (decision 0268), and it is refused on every verb
/// before the first read, a file that exists and one that does not alike.
#[test]
fn a_wire_profile_may_not_name_a_data_file_on_any_verb() {
    let dir = tempfile::tempdir().expect("temp dir");
    let real = dir.path().join("bars.csv");
    std::fs::write(&real, "time,open,high,low,close,volume\n1700000000,1,1,1,1,1\n").unwrap();
    let missing = dir.path().join("no-such.csv");
    let with_file = |p: &std::path::Path, extra: &str| {
        let line = format!("file = {:?}\n", p.display().to_string());
        format!(
            "{}{extra}",
            MINIMAL_BAR_PROFILE.replacen("kind = \"bar\"\n", &format!("kind = \"bar\"\n{line}"), 1)
        )
    };

    let mut client =
        BacktesthubClient::connect(spawn_server(vike_strategy_lab::stand_in)).expect("connect");
    let mut ask = |verb: &str, toml: &str| match verb {
        "run_backtest" => client.run_backtest(toml),
        "run_sweep" => client.run_paramscan_profile(toml, None, None),
        "run_walk_forward" => client.run_walkforward_profile(toml),
        other => panic!("not a verb: {other}"),
    };
    for (verb, extra) in [
        ("run_backtest", ""),
        ("run_sweep", "[paramscan]\nsize.order_units = [1.0, 2.0]\n"),
        ("run_walk_forward", "[walkforward]\nn_splits = 2\n"),
    ] {
        let there = ask(verb, &with_file(&real, extra))
            .expect_err("a file that exists is refused")
            .to_string();
        let absent = ask(verb, &with_file(&missing, extra))
            .expect_err("an absent one is refused")
            .to_string();
        assert_eq!(there, absent, "{verb}: the answer says whether the file exists");
        assert!(there.contains("`data.file`") && there.contains("--local"), "{verb}: {there}");
    }
}

/// The inline table is the spelling that crosses the wire, and it still does: the fence is on the
/// file, not on the settlement source.
#[test]
fn inline_winners_still_cross_the_wire() {
    let mut client = BacktesthubClient::connect(spawn_server_with_a_bar()).expect("connect");
    let toml =
        resolution_profile("[exchange.resolution.winners]\n\"btc-updown-5m-1775001600\" = 0", "");
    let json = client.run_backtest(&toml).expect("inline winners run");
    let report: serde_json::Value = serde_json::from_str(&json).expect("a report");
    assert!(report.is_object(), "the report is JSON: {json}");
}

/// A malformed profile gets a clean refusal frame, and the server keeps serving — one bad
/// request never takes down the accept loop. (`from = "999999"` > `to = "100000"` fails
/// `ProfileBacktest::from_toml_str`'s validation SERVER-side, which is where the client ships it.)
#[test]
fn invalid_profile_yields_error_not_a_dropped_connection() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let invalid = MINIMAL_BAR_PROFILE.replace("from = \"0\"", "from = \"999999\"");

    let mut client = BacktesthubClient::connect(addr).expect("connect");
    match client.run_backtest(&invalid) {
        Err(msg) => assert!(!msg.to_string().is_empty(), "expected a server-side validation error"),
        Ok(_) => panic!("an invalid (from > to) profile must not produce a report"),
    }

    let mut client2 = BacktesthubClient::connect(addr).expect("reconnect");
    client2.ping().expect("server still serving after an invalid request");
}

/// The `list_strategies` verb round-trips, and the handshake advertises it — the roster IS the
/// daemon's `strategies/` folder: every `.rs` and `.rhai` file under it, subfolders included, by its
/// path, sorted, a broken file listed too, and nothing else in the folder.
#[test]
fn list_strategies_round_trips_the_folder() {
    let folder = tempfile::tempdir().expect("a strategies folder");
    std::fs::create_dir_all(folder.path().join("trend")).unwrap();
    std::fs::write(folder.path().join("trend/demo.rhai"), "fn on_bar() {}\n").unwrap();
    std::fs::write(folder.path().join("broken.rs"), "no header\n").unwrap();
    std::fs::write(folder.path().join("notes.txt"), "not a strategy\n").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let study = StudyDirs {
        strategies: vike_backtesthub::studio_run::StrategyFiles::hub(
            vike_strategy::file::scan::StrategyRoots::mine_only(folder.path().to_path_buf()),
        ),
        ..StudyDirs::working_directory()
    };
    thread::spawn(move || {
        let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
        let _ = serve_authed(listener, store, study, None, SERVER_IDLE_READ_TIMEOUT);
    });
    let mut client = BacktesthubClient::connect(addr).expect("connect");

    let roster = client.list_strategies().expect("list_strategies must return the roster");
    assert_eq!(roster, vec!["broken.rs".to_string(), "trend/demo.rhai".to_string()]);
    assert!(
        client.features().iter().any(|f| f == "list_strategies"),
        "server must advertise the list_strategies feature: {:?}",
        client.features()
    );
}

/// **What a Studio lists and opens** (`FEATURE_STRATEGY_FILES`): every file of the folder with its
/// states in the scan's words, the `edited` mark against the shipped twin, and one file's text. A
/// path that leaves the folder is refused with the scan's words, and the connection survives.
#[test]
fn the_strategy_files_are_listed_with_their_states_and_opened_by_path() {
    let project = tempfile::tempdir().expect("a project");
    let dir = project.path().join("strategies");
    let shipped = project.path().join("vendor").join("vike-strategies");
    std::fs::create_dir_all(dir.join("trend")).unwrap();
    std::fs::create_dir_all(shipped.join("trend")).unwrap();
    let example = "//! Planted.\n//!\n//! ```toml\n//! [strategy]\n//! ```\npub fn build() {}\n";
    std::fs::write(dir.join("trend/example.rs"), example).unwrap();
    std::fs::write(shipped.join("trend/example.rs"), "//! the shipped text\n").unwrap();
    std::fs::write(dir.join("broken.rhai"), "fn on_bar() {}\n").unwrap();
    let addr = spawn_files_server(dir.clone(), None);
    let mut client = BacktesthubClient::connect(addr).expect("connect");
    assert!(client.features().iter().any(|f| f == FEATURE_STRATEGY_FILES));

    let files = client.list_strategy_files().expect("the folder is listed");
    let paths: Vec<&str> = files.iter().map(|f| f.file.as_str()).collect();
    assert_eq!(paths, ["broken.rhai", "trend/example.rs"]);
    assert!(files[0].broken.starts_with("no header"), "{:?}", files[0]);
    assert_eq!((&files[0].build, files[0].edited), (&None, false), "{:?}", files[0]);
    assert_eq!(files[1].build, Some(StrategyFileBuildWire::NotBuilt), "{:?}", files[1]);
    assert!(files[1].broken.is_empty() && files[1].edited, "{:?}", files[1]);

    assert_eq!(client.read_strategy_file("trend/example.rs").expect("opened"), example);
    let refused =
        client.read_strategy_file("../secret.rs").expect_err("outside the folder").to_string();
    assert!(refused.contains("not a path inside the strategies folder"), "{refused}");
    let missing = client.read_strategy_file("trend/none.rs").expect_err("no such file").to_string();
    assert!(missing.contains("cannot read it"), "{missing}");
    client.ping().expect("the connection survives every refusal");
}

/// A backtesthub over the strategies folder `dir`, keyed with `keys` (key-less when `None`); its
/// address. Its project is the folder each test planted `dir` in ([`spawn_files_server_in`]).
fn spawn_files_server(
    dir: std::path::PathBuf,
    keys: Option<vike_hub_protocol::auth::HubKeys>,
) -> SocketAddr {
    let project = dir.parent().expect("a folder planted in a project").to_path_buf();
    spawn_files_server_in(&project, dir, keys)
}

/// [`spawn_files_server`] of the strategies folder `dir` in `project`: the project whose settings name the live
/// mounts, whose `vendor/vike-strategies` is the library (what the `edited` mark reads the shipped twin under) and
/// under which every user's home sits.
fn spawn_files_server_in(
    project: &std::path::Path,
    dir: std::path::PathBuf,
    keys: Option<vike_hub_protocol::auth::HubKeys>,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    // The project's activity journal (row 11.1), as a serving daemon keeps it.
    let process = vike_change_journal::ChangeProcess::new("vike-backtesthub", 1, "0");
    let study = StudyDirs {
        project_root: Some(project.to_path_buf()),
        activity: Some(vike_change_journal::ChangeJournal::activity_in(project, process)),
        strategies: vike_backtesthub::studio_run::StrategyFiles::hub(
            vike_strategy::file::scan::StrategyRoots {
                library: Some(project.join("vendor").join("vike-strategies")),
                mine: dir,
            },
        ),
        ..StudyDirs::working_directory()
    };
    thread::spawn(move || {
        let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
        let _ = serve_authed(listener, store, study, keys, SERVER_IDLE_READ_TIMEOUT);
    });
    addr
}

/// The hub key pair the strategy-file save tests serve and sign with.
fn files_keys() -> vike_hub_protocol::auth::HubKeys {
    vike_hub_protocol::auth::HubKeys::new(b"observe-files".to_vec(), b"control-files".to_vec())
}

/// A Control client of a keyed backtesthub over `dir` in `project`.
fn control_client(project: &std::path::Path, dir: &std::path::Path) -> BacktesthubClient {
    let addr = spawn_files_server_in(project, dir.to_path_buf(), Some(files_keys()));
    BacktesthubClient::connect_authed(addr, &files_keys(), vike_hub_protocol::auth::Scope::Write)
        .expect("Control connect")
}

/// A strategy file with a header, as a save sends it.
const SAVED_RS: &str = "//! Saved.\n//!\n//! ```toml\n//! [strategy]\n//! ```\npub fn build() {}\n";

/// **A Studio save writes the file, answers its new sha256 and states, and an overwrite is atomic**
/// (the owner's ruling of 2026-11-13: the backtesthub manages the strategy files). The folder that
/// did not exist is created; the second save replaces the text whole and leaves no temporary file
/// beside it; the list shows what the answer said; a `.rhai` file with no header saves and is listed
/// broken, as the scan lists it.
#[test]
fn a_saved_strategy_file_answers_its_sha_and_state_and_an_overwrite_is_atomic() {
    let project = tempfile::tempdir().expect("a project");
    let dir = project.path().join("strategies");
    let mut client = control_client(project.path(), &dir);

    let (sha, entry) = client.save_strategy_file("trend/saved.rs", SAVED_RS).expect("saved");
    assert_eq!(sha, vike_hub_protocol::hash::sha256_hex(SAVED_RS.as_bytes()));
    assert_eq!(entry.file, "trend/saved.rs");
    assert_eq!(entry.build, Some(StrategyFileBuildWire::NotBuilt), "{entry:?}");
    assert!(entry.broken.is_empty() && !entry.edited, "{entry:?}");
    assert_eq!(std::fs::read_to_string(dir.join("trend/saved.rs")).unwrap(), SAVED_RS);

    let second = SAVED_RS.replace("Saved.", "Saved again.");
    let (sha2, _) = client.save_strategy_file("trend/saved.rs", &second).expect("overwritten");
    assert_ne!(sha2, sha);
    assert_eq!(std::fs::read_to_string(dir.join("trend/saved.rs")).unwrap(), second);
    let leftovers: Vec<String> = std::fs::read_dir(dir.join("trend"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(leftovers, ["saved.rs"], "the temporary file is renamed over, never left");

    let (_, rhai) = client.save_strategy_file("note.rhai", "fn on_bar() {}\n").expect("saved");
    assert!(rhai.broken.starts_with("no header") && rhai.build.is_none(), "{rhai:?}");
    let listed = client.list_strategy_files().expect("listed");
    assert_eq!(
        listed.iter().find(|f| f.file == "trend/saved.rs").and_then(|f| f.build.clone()),
        Some(StrategyFileBuildWire::NotBuilt)
    );
    assert!(listed.iter().any(|f| f.file == "note.rhai" && f.broken.starts_with("no header")));
}

/// **A save path that leaves the folder, or is not a strategy file, is refused and writes nothing**:
/// absolute, `..`, another extension, empty; and on unix a folder on the way that is a link out of
/// the folder, and a destination that is a link. The connection survives every refusal.
#[test]
fn a_save_path_outside_the_folder_or_of_another_kind_is_refused_and_writes_nothing() {
    let project = tempfile::tempdir().expect("a project");
    let dir = project.path().join("strategies");
    std::fs::create_dir_all(&dir).unwrap();
    let mut client = control_client(project.path(), &dir);
    let absolute = project.path().join("abs.rs").display().to_string();
    for bad in ["../escape.rs", "a/../../escape.rs", absolute.as_str(), "trend/x.txt", ""] {
        let err = client.save_strategy_file(bad, SAVED_RS).expect_err(bad).to_string();
        assert!(
            err.contains("not a path inside the strategies folder")
                || err.contains("neither a .rs nor a .rhai"),
            "{bad:?}: {err}"
        );
    }
    assert!(!project.path().join("escape.rs").exists() && !project.path().join("abs.rs").exists());

    #[cfg(unix)]
    {
        let outside = project.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("linked")).unwrap();
        let err = client
            .save_strategy_file("linked/evil.rs", SAVED_RS)
            .expect_err("a linked folder")
            .to_string();
        assert!(err.contains("is not saved") && err.contains("link"), "{err}");
        assert!(!outside.join("evil.rs").exists(), "nothing was written outside");

        std::fs::write(outside.join("theirs.rs"), "keep\n").unwrap();
        std::os::unix::fs::symlink(outside.join("theirs.rs"), dir.join("theirs.rs")).unwrap();
        let err = client
            .save_strategy_file("theirs.rs", SAVED_RS)
            .expect_err("a linked file")
            .to_string();
        assert!(err.contains("a link is not written through"), "{err}");
        assert_eq!(std::fs::read_to_string(outside.join("theirs.rs")).unwrap(), "keep\n");
    }
    client.ping().expect("the connection survives every refusal");
}

/// **A save needs the Control scope**: an Observe connection to a keyed daemon is refused by the
/// scope check, and a daemon with NO hub keys (which authenticates nothing) refuses every save in
/// words. Nothing is written either way.
#[test]
fn a_save_needs_the_control_scope_and_a_keyless_daemon_refuses_it() {
    let project = tempfile::tempdir().expect("a project");
    let dir = project.path().join("strategies");
    std::fs::create_dir_all(&dir).unwrap();

    let keyed = spawn_files_server(dir.clone(), Some(files_keys()));
    let mut observe = BacktesthubClient::connect_authed(
        keyed,
        &files_keys(),
        vike_hub_protocol::auth::Scope::Read,
    )
    .expect("Observe");
    let err =
        observe.save_strategy_file("a.rs", SAVED_RS).expect_err("Observe may not save").to_string();
    assert!(err.contains("SaveStrategyFile requires the control scope"), "{err}");
    assert!(err.contains("[hub.command.above_role]"), "the loop's one id: {err}");
    assert!(observe.list_strategy_files().is_ok(), "...while it may list");

    let keyless = spawn_files_server(dir.clone(), None);
    let mut anyone = BacktesthubClient::connect(keyless).expect("connect");
    let err =
        anyone.save_strategy_file("a.rs", SAVED_RS).expect_err("no keys, no save").to_string();
    assert!(err.contains("has no hub keys"), "{err}");
    assert!(!dir.join("a.rs").exists(), "nothing was written");
}

/// **A device's row is re-read before every write** (decision 0288 item 4): a control device saves, its role
/// lowered to `observe` refuses the next save with `access denied`, its revoke likewise, and the list (a read) is
/// still answered on the same connection. Nothing is written after the first save, and the activity journal (row
/// 11.1) holds ONE record, the accepted save's, naming alice's device and never the file's text.
#[test]
fn a_lowered_role_or_a_revoke_refuses_the_next_save_and_reads_go_on() {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use vike_hub_protocol::access::{ACCESS_DENIED, AccessEntry, AccessList, DeviceKey};

    let project = tempfile::tempdir().expect("a project");
    let dir = project.path().join("strategies");
    let (key, _) = DeviceKey::generate().expect("a device key");
    let rows = Arc::new(Mutex::new(HashMap::from([(
        key.key_id(),
        AccessEntry {
            person: "alice".into(),
            device: "macbook".into(),
            role: "control".into(),
            public_key: key.public_key().to_vec(),
            revoked: false,
        },
    )])));
    let list = {
        let rows = Arc::clone(&rows);
        AccessList::new(move |key_id| rows.lock().unwrap().get(key_id).cloned())
    };
    let addr = spawn_files_server(dir.clone(), Some(files_keys().with_access(list)));
    let device = vike_hub_protocol::auth::HubKeys::of_device(key.clone());
    let mut client =
        BacktesthubClient::connect_authed(addr, &device, vike_hub_protocol::auth::Scope::Write)
            .expect("a control device connects");

    client.save_strategy_file("a.rs", SAVED_RS).expect("a live control device saves");
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().role = "observe".into();
    let err = client.save_strategy_file("b.rs", SAVED_RS).expect_err("a lowered role").to_string();
    assert!(err.contains(ACCESS_DENIED), "{err}");
    assert!(client.list_strategy_files().is_ok(), "reads go on");

    {
        let mut rows = rows.lock().unwrap();
        let row = rows.get_mut(&key.key_id()).unwrap();
        row.role = "control".into();
        row.revoked = true;
    }
    let err = client.save_strategy_file("c.rs", SAVED_RS).expect_err("a revoke").to_string();
    assert!(err.contains(ACCESS_DENIED), "{err}");
    assert!(client.list_strategy_files().is_ok(), "reads go on after a revoke");
    assert!(dir.join("a.rs").exists() && !dir.join("b.rs").exists() && !dir.join("c.rs").exists());

    let lines = activity_lines(project.path());
    assert_eq!(
        lines.len(),
        1,
        "one accepted write; the refused and the reads leave none: {lines:?}"
    );
    let record: serde_json::Value = serde_json::from_str(&lines[0]).expect("JSON");
    assert_eq!(record["target"]["verb"], "SaveStrategyFile");
    assert_eq!(record["actor"]["person"], "alice");
    assert_eq!(record["actor"]["device"], "macbook");
    assert_eq!(record["actor"]["key_id"], key.key_id());
    assert!(!lines[0].contains("pub fn build"), "never the file's text: {}", lines[0]);
}

/// Every line of the activity journal under `<project>/activity` (row 11.1), its month files in name order.
fn activity_lines(project: &std::path::Path) -> Vec<String> {
    let dir = project.join(vike_change_journal::ACTIVITY_DIR);
    let mut months: Vec<_> = std::fs::read_dir(&dir)
        .expect("the activity journal")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .collect();
    months.sort();
    months
        .iter()
        .flat_map(|p| {
            std::fs::read_to_string(p).expect("read").lines().map(str::to_owned).collect::<Vec<_>>()
        })
        .collect()
}

/// **The command table on the backtest plane** (decision 0288's amendment of 2026-12-10): a `backtester` device on a
/// Write connection lists and saves its strategy files and runs a profile, which the table opens to it (the one row it
/// closed, the Studio's whole run, is retired: the research-cloud plan's row 5.4); a `trader` saves on the same daemon.
#[test]
fn a_backtester_saves_its_strategies_and_runs_a_profile() {
    use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::{HubKeys, Scope};

    let project = tempfile::tempdir().expect("a project");
    let dir = project.path().join("strategies");
    let (backtester, _) = DeviceKey::generate().expect("a device key");
    let (trader, _) = DeviceKey::generate().expect("a device key");
    let rows: Vec<(String, AccessEntry)> = [(&backtester, "backtester"), (&trader, "control")]
        .into_iter()
        .map(|(key, role)| {
            let entry = AccessEntry {
                person: "alice".into(),
                device: format!("pc-{role}"),
                role: role.into(),
                public_key: key.public_key().to_vec(),
                revoked: false,
            };
            (key.key_id(), entry)
        })
        .collect();
    let list = AccessList::new(move |key_id| {
        rows.iter().find(|(id, _)| id == key_id).map(|(_, entry)| entry.clone())
    });
    let addr = spawn_files_server(dir.clone(), Some(files_keys().with_access(list)));

    let mut client =
        BacktesthubClient::connect_authed(addr, &HubKeys::of_device(backtester), Scope::Write)
            .expect("a backtester authenticates at Write");
    assert!(client.list_strategy_files().is_ok(), "the table opens the list");
    client.save_strategy_file("a.rs", SAVED_RS).expect("the table opens the save");
    // Whatever the run itself answers (this daemon's store is empty), the table does not refuse it.
    let run = client.run_backtest(MINIMAL_BAR_PROFILE);
    assert!(
        !run.as_ref().err().is_some_and(|why| why.to_string().contains("hub.command.above_role")),
        "the table opens a profile run to a backtester: {run:?}"
    );
    assert!(client.list_strategy_files().is_ok(), "the connection survives the run");

    let mut client =
        BacktesthubClient::connect_authed(addr, &HubKeys::of_device(trader), Scope::Write)
            .expect("a trader authenticates at Write");
    client.save_strategy_file("b.rs", SAVED_RS).expect("a trader saves too");
    assert!(dir.join("a.rs").exists() && dir.join("b.rs").exists());

    // The activity journal (row 11.1): each accepted write once, by its device, the run with its job's id. The two lists
    // and the client's fetch of the run's result (a job's answer, polled) change nothing and leave none.
    let records: Vec<serde_json::Value> = activity_lines(project.path())
        .iter()
        .map(|l| serde_json::from_str(l).expect("JSON"))
        .collect();
    let seen: Vec<_> = records
        .iter()
        .map(|r| (r["target"]["verb"].as_str().unwrap(), r["actor"]["device"].as_str().unwrap()))
        .collect();
    assert_eq!(
        seen,
        [
            ("SaveStrategyFile", "pc-backtester"),
            ("RunBacktest", "pc-backtester"),
            ("SaveStrategyFile", "pc-control")
        ],
        "{records:#?}"
    );
    assert!(
        records[1]["target"]["run"].as_str().is_some_and(|run| !run.is_empty()),
        "{records:#?}"
    );
    assert!(records[0]["target"].get("run").is_none(), "a save names no run");
}

/// **The door works as the user it names, and one user's job is no other's** (the cloud plan's row 10.4): over one
/// daemon, the research cloud's door acting for `u42` submits a job and reads its state; acting for `u43` it can read
/// neither its state nor its answer and cannot cancel it (each is `backtest.job.unknown`, as an id never submitted),
/// and the box's owner, whose device works for `local`, finds it no more than `u43` does.
#[test]
fn the_door_works_as_the_user_it_names_and_no_user_reaches_anothers_job() {
    use vike_hub_protocol::access::{ACCESSHUB_DEVICE, AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::{HubKeys, Scope};

    let project = tempfile::tempdir().expect("a project");
    let (door, _) = DeviceKey::generate().expect("a device key");
    let (owner, _) = DeviceKey::generate().expect("a device key");
    let rows: Vec<(String, AccessEntry)> = [
        (&door, ACCESSHUB_DEVICE.person, ACCESSHUB_DEVICE.device, "backtester"),
        (&owner, "alice", "pc", "control"),
    ]
    .into_iter()
    .map(|(key, person, device, role)| {
        let entry = AccessEntry {
            person: person.into(),
            device: device.into(),
            role: role.into(),
            public_key: key.public_key().to_vec(),
            revoked: false,
        };
        (key.key_id(), entry)
    })
    .collect();
    let list = AccessList::new(move |key_id| {
        rows.iter().find(|(id, _)| id == key_id).map(|(_, entry)| entry.clone())
    });
    let addr =
        spawn_files_server(project.path().join("strategies"), Some(files_keys().with_access(list)));
    let connect = |keys: &HubKeys| {
        BacktesthubClient::connect_authed(addr, keys, Scope::Write).expect("admitted")
    };
    let acting = |user: &str| connect(&HubKeys::of_device(door.clone()).acting_for(user, None));

    let run = Request::RunBacktest(MINIMAL_BAR_PROFILE.to_string());
    let job = acting("u42").submit_job(run).expect("a job of u42's").job;
    assert_eq!(acting("u42").job_status(&job).expect("u42 reads its own job").job, job);
    let unknown = |answer: Result<String, vike_hub_protocol::call::HubCallError>| match answer {
        Err(e) => assert!(e.to_string().contains("backtest.job.unknown"), "{e}"),
        Ok(seen) => panic!("another user's job was answered: {seen}"),
    };
    for mut other in [acting("u43"), connect(&HubKeys::of_device(owner.clone()))] {
        unknown(other.job_status(&job).map(|wire| wire.job));
        unknown(other.cancel_job(&job).map(|wire| wire.job));
        unknown(other.job_result(&job).map(|answer| format!("{answer:?}")));
    }
    let state = acting("u42").job_status(&job).expect("still u42's").state;
    assert_ne!(
        state,
        vike_backtesthub_client::job::JobStateWire::Cancelled,
        "no other user's cancel reached it"
    );
}

/// A project whose settings store has the live switch on and an ACTIVE daemon profile mounting `trend/live.rs`.
fn live_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("a project");
    let settings = project.path().join(vike_paths::state_path::PROJECT_SETTINGS_DIR);
    vike_secrets::live_strategy::plant_live_mount_for_test(&settings, "trend/live.rs")
        .expect("a live mount of trend/live.rs");
    project
}

/// The OWNER's strategies folder of `project` (`users/local/strategies`), the one folder a live mount trades from.
fn owners_folder(project: &std::path::Path) -> std::path::PathBuf {
    vike_strategy::file::scan::StrategyRoots::of_project(project).mine
}

/// **A save over a file a LIVE mount trades** (the owner's ruling of 2026-12-10): a `backtester` is refused it
/// outright, a `trader` is asked to confirm and saves once confirmed, the box's own key likewise; a file no live
/// mount trades saves as before. Nothing is written by a refusal.
#[test]
fn a_save_over_a_live_traded_file_needs_a_trader_and_a_confirmation() {
    use vike_backtesthub_client::strategy_save::asks_live_confirm;
    use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::{HubKeys, Scope};

    let project = live_project();
    let dir = owners_folder(project.path());
    let (backtester, _) = DeviceKey::generate().expect("a device key");
    let (trader, _) = DeviceKey::generate().expect("a device key");
    let rows: Vec<(String, AccessEntry)> = [(&backtester, "backtester"), (&trader, "control")]
        .into_iter()
        .map(|(key, role)| {
            let entry = AccessEntry {
                person: "alice".into(),
                device: format!("pc-{role}"),
                role: role.into(),
                public_key: key.public_key().to_vec(),
                revoked: false,
            };
            (key.key_id(), entry)
        })
        .collect();
    let list = AccessList::new(move |key_id| {
        rows.iter().find(|(id, _)| id == key_id).map(|(_, entry)| entry.clone())
    });
    let addr =
        spawn_files_server_in(project.path(), dir.clone(), Some(files_keys().with_access(list)));

    let mut client =
        BacktesthubClient::connect_authed(addr, &HubKeys::of_device(backtester), Scope::Write)
            .expect("a backtester authenticates at Write");
    client.save_strategy_file("trend/other.rs", SAVED_RS).expect("a file no live mount trades");
    let err = client
        .save_strategy_file_confirmed_live("trend/live.rs", SAVED_RS)
        .expect_err("a backtester may not confirm");
    assert!(err.to_string().contains("[backtest.strategy_save.live_below_trader]"), "{err}");
    assert!(!asks_live_confirm(&err), "nothing to confirm for a backtester");

    let mut client =
        BacktesthubClient::connect_authed(addr, &HubKeys::of_device(trader), Scope::Write)
            .expect("a trader authenticates at Write");
    let err = client.save_strategy_file("trend/live.rs", SAVED_RS).expect_err("unconfirmed");
    assert!(asks_live_confirm(&err) && err.to_string().contains("bybit BTCUSDT"), "{err}");
    assert!(!dir.join("trend/live.rs").exists(), "a refusal writes nothing");
    client.save_strategy_file_confirmed_live("trend/live.rs", SAVED_RS).expect("confirmed");
    assert!(dir.join("trend/live.rs").exists());

    let mut own = control_client(project.path(), &dir);
    let err =
        own.save_strategy_file("trend/live.rs", SAVED_RS).expect_err("the box's key asks too");
    assert!(asks_live_confirm(&err), "{err}");
    own.save_strategy_file_confirmed_live("trend/live.rs", SAVED_RS).expect("and saves confirmed");

    // The strategy library is never written, by anyone, confirmed or not.
    let library = "vendor/vike-strategies/trend/x.rs";
    let err = own.save_strategy_file_confirmed_live(library, SAVED_RS).expect_err("the library");
    assert!(err.to_string().contains("[backtest.strategy_save.library]"), "{err}");
    let err =
        client.save_strategy_file_confirmed_live(library, SAVED_RS).expect_err("a trader too");
    assert!(err.to_string().contains("[backtest.strategy_save.library]"), "{err}");
    assert!(!dir.join(library).exists(), "nothing written");
}

/// **A research-cloud user's OWN file is no live mount's** (a live mount trades the owner's `trend/live.rs`): the door
/// acting for `u42` saves `trend/live.rs`, a name the library holds too, unasked; it lands in `u42`'s home as `u42`'s
/// copy, and neither the owner's traded file nor the library's is touched. The owner's own save of the traded file is
/// still judged (`a_save_over_a_live_traded_file_needs_a_trader_and_a_confirmation`).
#[test]
fn a_cloud_users_own_file_of_a_live_traded_name_saves_unasked() {
    use vike_hub_protocol::access::{ACCESSHUB_DEVICE, AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::{HubKeys, Scope};

    let project = live_project();
    let owners = owners_folder(project.path()).join("trend/live.rs");
    let library = project.path().join("vendor/vike-strategies/trend/live.rs");
    for planted in [&owners, &library] {
        std::fs::create_dir_all(planted.parent().expect("a folder")).expect("mkdir");
        std::fs::write(planted, "//! The owner's.\n").expect("plant");
    }
    let (door, _) = DeviceKey::generate().expect("a device key");
    let entry = AccessEntry {
        person: ACCESSHUB_DEVICE.person.into(),
        device: ACCESSHUB_DEVICE.device.into(),
        role: "backtester".into(),
        public_key: door.public_key().to_vec(),
        revoked: false,
    };
    let id = door.key_id();
    let list = AccessList::new(move |key_id| (key_id == id).then(|| entry.clone()));
    let addr = spawn_files_server_in(
        project.path(),
        owners_folder(project.path()),
        Some(files_keys().with_access(list)),
    );
    let keys = HubKeys::of_device(door).acting_for("u42", None);
    let mut client =
        BacktesthubClient::connect_authed(addr, &keys, Scope::Write).expect("the door for u42");

    client.save_strategy_file("trend/live.rs", SAVED_RS).expect("u42's own file, no mount's");
    let theirs = project.path().join("users/u42/strategies/trend/live.rs");
    assert_eq!(std::fs::read_to_string(theirs).expect("u42's copy"), SAVED_RS);
    for untouched in [owners, library] {
        assert_eq!(std::fs::read_to_string(untouched).expect("read"), "//! The owner's.\n");
    }
}

/// **A research-cloud user's save reads none of the box's live records**: on a live box whose runtime-mounts record
/// cannot be read, the door acting for `u42` saves unasked, while the box's own key (`local`) is still refused
/// `live_unread`, nothing written.
#[test]
fn a_cloud_users_save_skips_the_live_records_that_still_refuse_local() {
    use vike_hub_protocol::access::{ACCESSHUB_DEVICE, AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::{HubKeys, Scope};

    let project = live_project();
    let record = runtime_mounts_record(project.path());
    std::fs::create_dir_all(record.parent().expect("a folder")).expect("mkdir");
    std::fs::write(&record, "not json").expect("an unreadable record");
    let (door, _) = DeviceKey::generate().expect("a device key");
    let entry = AccessEntry {
        person: ACCESSHUB_DEVICE.person.into(),
        device: ACCESSHUB_DEVICE.device.into(),
        role: "backtester".into(),
        public_key: door.public_key().to_vec(),
        revoked: false,
    };
    let id = door.key_id();
    let list = AccessList::new(move |key_id| (key_id == id).then(|| entry.clone()));
    let dir = owners_folder(project.path());
    let addr =
        spawn_files_server_in(project.path(), dir.clone(), Some(files_keys().with_access(list)));
    let keys = HubKeys::of_device(door).acting_for("u42", None);
    let mut client =
        BacktesthubClient::connect_authed(addr, &keys, Scope::Write).expect("the door for u42");
    client.save_strategy_file("trend/live.rs", SAVED_RS).expect("u42's save reads no live record");
    let theirs = project.path().join("users/u42/strategies/trend/live.rs");
    assert_eq!(std::fs::read_to_string(theirs).expect("u42's copy"), SAVED_RS);

    let mut own = control_client(project.path(), &dir);
    let err = own.save_strategy_file_confirmed_live("trend/live.rs", SAVED_RS).expect_err("local");
    assert!(err.to_string().contains("[backtest.strategy_save.live_unread]"), "{err}");
    assert!(!dir.join("trend/live.rs").exists(), "a refusal writes nothing");
}

/// The runtime-mounts record of `project` (`vike_tradehub_core::mount_topology`'s file), spelled from its constants.
fn runtime_mounts_record(project: &std::path::Path) -> std::path::PathBuf {
    use vike_paths::state_path::{
        PROJECT_SETTINGS_DIR, RUNTIME_MOUNTS_FILE, RUNTIME_MOUNTS_SUBDIR, STATE_SUBDIR,
        STRATEGY_STATE_SUBDIR,
    };
    project
        .join(PROJECT_SETTINGS_DIR)
        .join(STATE_SUBDIR)
        .join(STRATEGY_STATE_SUBDIR)
        .join(RUNTIME_MOUNTS_SUBDIR)
        .join(RUNTIME_MOUNTS_FILE)
}

/// **The home's one file service meets the strategy save's guards** (the cloud plan's row 11.5): a write or delete of
/// a file a LIVE mount trades asks the same confirmation `SaveStrategyFile` asks, a name in the library's spelling is
/// never written, and a daemon with no hub keys writes no home file at all while it still lists one.
#[test]
fn a_home_file_write_meets_the_live_verdict_the_library_and_the_key_less_refusal() {
    use vike_backtesthub_client::home_files::{HomeFileAnswer, HomeFileRequest};
    use vike_backtesthub_client::strategy_save::asks_live_confirm;

    let save = |path: &str, confirm_live: bool| HomeFileRequest::Save {
        path: path.into(),
        text: SAVED_RS.into(),
        confirm_live,
    };
    let project = live_project();
    let dir = owners_folder(project.path());
    let mut own = control_client(project.path(), &dir);
    let err = own.home_file(save("strategies/trend/live.rs", false)).expect_err("unconfirmed");
    assert!(asks_live_confirm(&err), "{err}");
    let delete =
        HomeFileRequest::Delete { path: "strategies/trend/live.rs".into(), confirm_live: false };
    let err = own.home_file(delete).expect_err("a delete is judged as a save");
    assert!(asks_live_confirm(&err), "{err}");
    assert!(!dir.join("trend/live.rs").exists(), "a refusal writes nothing");
    let saved = own.home_file(save("strategies/trend/live.rs", true)).expect("confirmed");
    assert!(matches!(saved, HomeFileAnswer::Saved { .. }), "{saved:?}");
    assert_eq!(std::fs::read_to_string(dir.join("trend/live.rs")).unwrap(), SAVED_RS);

    let library = "strategies/vendor/vike-strategies/trend/x.rs";
    let err = own.home_file(save(library, true)).expect_err("the library").to_string();
    assert!(err.contains("[backtest.strategy_save.library]"), "{err}");

    let addr = spawn_files_server_in(project.path(), dir.clone(), None);
    let mut anyone = BacktesthubClient::connect(addr).expect("connect");
    let err = anyone
        .home_file(save("strategies/other.rs", false))
        .expect_err("no keys, no write")
        .to_string();
    assert!(err.contains("HomeFile refused: this backtesthub has no hub keys"), "{err}");
    assert!(!dir.join("other.rs").exists(), "nothing written");
    let listed = anyone.home_file(HomeFileRequest::List { folder: "strategies/trend".into() });
    assert!(matches!(listed, Ok(HomeFileAnswer::Listed { entries, .. }) if entries.len() == 1));
}

/// Decision 0288 item 8 (the owner: never cut security): the SERVED backtesthub always authenticates, by the list
/// over its settings directory (`backtesthub_server::access_list`). An EMPTY list refuses every device, saying how to
/// register the first; the list is read at every handshake, never decided once at boot, so the first row written
/// admits its device on the SAME running server.
#[test]
fn an_empty_access_list_refuses_every_device_until_its_first_row_is_written() {
    use vike_hub_protocol::access::{DeviceKey, NO_DEVICE_REGISTERED};
    use vike_hub_protocol::auth::{HubKeys, Scope};

    let project = tempfile::tempdir().expect("a project");
    let settings = project.path().join("settings");
    vike_secrets::create_store(Some(settings.to_str().expect("utf-8 temp path")))
        .expect("an empty settings database");
    let list = vike_backtesthub::backtesthub_server::access_list(settings.clone());
    let served = HubKeys::new(Vec::new(), Vec::new()).with_access(list);
    let addr = spawn_files_server(project.path().join("strategies"), Some(served));
    let (key, _) = DeviceKey::generate().expect("a device key");
    let device = HubKeys::of_device(key.clone());

    let Err(refused) = BacktesthubClient::connect_authed(addr, &device, Scope::Read) else {
        panic!("an empty list admits nobody");
    };
    assert!(refused.to_string().contains(NO_DEVICE_REGISTERED), "{refused}");

    vike_secrets::access::add_access_key(
        &settings,
        &vike_secrets::access::AccessKeyRow {
            key_id: key.key_id(),
            person: "owner".into(),
            device: "pc".into(),
            role: "observe".into(),
            public_key: key.public_key().to_vec(),
            granted_ms: 1,
            revoked_ms: None,
        },
    )
    .expect("the first row is written");
    let mut client = BacktesthubClient::connect_authed(addr, &device, Scope::Read)
        .expect("the listed device connects");
    assert!(client.list_strategy_files().is_ok(), "...and reads");
}

/// **One signature domain per hub** (decision 0288's amendment): a device's login signed for the DATAHUB or the
/// tradehub, over this daemon's own nonce and version, is refused here, so a client lured into signing a nonce
/// relayed from this daemon cannot be replayed onto it. The same login signed for the backtesthub is admitted.
#[test]
fn a_login_signed_for_another_hub_is_refused_and_one_for_this_hub_admitted() {
    use vike_backtesthub_client::proto::PROTO_VERSION;
    use vike_hub_protocol::access::{ACCESS_DENIED, AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::{BACKTESTHUB_DOMAIN, DATAHUB_DOMAIN, Domain, Scope};

    let (key, _) = DeviceKey::generate().expect("a device key");
    let entry = AccessEntry {
        person: "alice".into(),
        device: "macbook".into(),
        role: "control".into(),
        public_key: key.public_key().to_vec(),
        revoked: false,
    };
    let id = key.key_id();
    let list = AccessList::new(move |key_id| (key_id == id).then(|| entry.clone()));
    let project = tempfile::tempdir().expect("a project");
    let addr =
        spawn_files_server(project.path().join("strategies"), Some(files_keys().with_access(list)));
    let login = |domain: Domain| {
        let mut stream = TcpStream::connect(addr).expect("connect");
        let hello = HandshakeFrame::Hello { proto_version: PROTO_VERSION };
        write_frame(&mut stream, &hello).expect("hello");
        let nonce = match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
            HandshakeReply::Welcome { nonce, .. } => {
                nonce.expect("a keyed daemon's Welcome carries a nonce")
            }
            other => panic!("expected Welcome, got {other:?}"),
        };
        let sig = key.sign(domain, &nonce, PROTO_VERSION, Scope::Write);
        let (key_id, scope) = (key.key_id(), Scope::Write);
        let auth = HandshakeFrame::PersonAuth { key_id, scope, sig, user: None, tariff: None };
        write_frame(&mut stream, &auth).expect("person auth");
        read_frame::<_, HandshakeReply>(&mut stream).expect("the answer")
    };
    for other in [DATAHUB_DOMAIN, Domain::new(b"vike-tradehub-auth\0")] {
        assert_matches!(
            login(other),
            HandshakeReply::AuthDenied { reason } if reason == ACCESS_DENIED
        );
    }
    assert_matches!(login(BACKTESTHUB_DOMAIN), HandshakeReply::AuthOk { scope: Scope::Write, .. });
}

/// ⚠ **The Studio's three verbs are RETIRED** (the research-cloud plan's row 5.4): no backtesthub advertises their
/// strings or the four that gated their fields, and an older Studio that sends one anyway (summarized, as it did) is
/// answered in words naming what replaced it (`vike_hub_protocol::plane::retired_verb`), never serde's unknown
/// variant, and the connection survives it.
#[test]
fn a_retired_studio_verb_is_refused_in_words_and_the_connection_survives() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let client = BacktesthubClient::connect(addr).expect("connect");
    for retired in [
        "run_slice",
        "run_paramscan",
        "run_walkforward",
        "walkforward_search",
        "slippage_model",
        "attach_funding",
        "rhai_parameters",
    ] {
        assert!(
            !client.features().iter().any(|f| f == retired),
            "no backtesthub advertises the retired {retired}: {:?}",
            client.features()
        );
    }
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    let older_studio = serde_json::json!({ "Summarized": { "RunSlice": {
        "spec": { "Rhai": "fn on_bar() {}" },
        "slice": { "venue": "binance", "symbols": ["BTCUSDT"], "interval": "1d", "start": null, "end": null,
                   "kind": "Bars" },
        "params": null,
    } } });
    write_frame(&mut stream, &older_studio).expect("write");
    match read_frame::<_, Response>(&mut stream).expect("the connection must survive") {
        Response::Error(msg) => {
            assert!(msg.starts_with("RunSlice is retired"), "named, with its cure: {msg}");
            assert!(msg.contains("RunBacktest"), "it names what replaced it: {msg}");
        }
        other => panic!("a retired verb must be refused in words, got {other:?}"),
    }
    write_frame(&mut stream, &Request::Ping).expect("write ping");
    assert_matches!(read_frame::<_, Response>(&mut stream), Ok(Response::Pong));
}

// ---------------------------------------------------------------------------------------------
// Stage 7: the SEARCH SELECTOR on the wire, and the research plane's study verb.
// ---------------------------------------------------------------------------------------------

/// [`MINIMAL_BAR_PROFILE`] plus the grid a parameter search needs. The axis is `size.order_units`, the units of
/// the `size` the `buy_hold` strategy above genuinely declares.
///
/// The SECTION is `[paramscan]`, and only that since the owner's ruling 20 (phase 4): a `[sweep]`
/// table is refused at load, held by `crates/vike-backtest/src/run/profile/tests/core_and_data.rs`'s
/// `the_grid_section_is_paramscan_and_sweep_is_refused`.
fn paramscan_profile() -> String {
    format!("{MINIMAL_BAR_PROFILE}\n[paramscan]\nsize.order_units = [1.0, 2.0]\n")
}

/// THE §15.1 ONE-ROSTER GATE'S SERVER LEG: every method the PROTOCOL says it can carry is one this
/// daemon resolves. A fifth entry in `SEARCH_METHODS` with no arm in `search::select` reddens here
/// as well as in the engine's own pin — and this is the leg that proves it over a SOCKET.
///
/// The store is empty, so a run closes no trades and the report is uninteresting. What is asserted
/// is that the method was ACCEPTED: the answer is not an "invalid --optimizer" refusal.
#[test]
fn every_protocol_method_is_accepted_by_the_daemon() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    for name in vike_model::run_request::search_methods::SEARCH_METHODS {
        let search = SearchSelectionWire {
            optimizer: Some(name.to_string()),
            // genetic REQUIRES a seed; supplying one for every method would be refused by the
            // owners rule, so it is supplied for exactly the method that owns it.
            seed: (name == "genetic").then(|| "7".to_string()),
            ..SearchSelectionWire::default()
        };
        write_frame(
            &mut stream,
            &Request::RunParamscanProfile {
                profile_toml: paramscan_profile(),
                rank_by: None,
                search: Some(search),
            },
        )
        .expect("write");
        match read_frame::<_, Response>(&mut stream).expect("the connection must survive") {
            Response::ParamscanReport(_) => {}
            Response::Error(msg) => panic!("{name} was refused: {msg}"),
            other => panic!("{name}: expected ParamscanReport, got {other:?}"),
        }
    }
}

/// A knob under a method that does not own it is refused BY NAME, over the wire, with the SAME
/// sentence `--local` produces — the property `search::select` exists for. Before stage 7 this argv
/// could not reach the daemon at all: `vike-trader` refused it at parse.
///
/// ⚠ Two rows, and the SECOND is the one that would rot quietly. `--trials` has ONE owner (tpe) and
/// `--seed` has TWO (tpe AND genetic), and `search::select::refuse_unowned_knob` renders EVERY owner
/// rather than the first — an operator who wrote `--seed 7` under the grid must be told about
/// genetic as well. A single-owner row cannot tell those two renderings apart.
#[test]
fn a_knob_under_the_wrong_method_is_refused_over_the_wire() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    for (label, search, owners) in [
        (
            "--trials",
            SearchSelectionWire {
                optimizer: Some("grid".to_string()),
                trials: Some("8".to_string()),
                ..SearchSelectionWire::default()
            },
            &["tpe"][..],
        ),
        (
            "--seed",
            SearchSelectionWire {
                optimizer: Some("grid".to_string()),
                seed: Some("7".to_string()),
                ..SearchSelectionWire::default()
            },
            &["tpe", "genetic"][..],
        ),
    ] {
        write_frame(
            &mut stream,
            &Request::RunParamscanProfile {
                profile_toml: paramscan_profile(),
                rank_by: None,
                search: Some(search),
            },
        )
        .expect("write");
        match read_frame::<_, Response>(&mut stream).expect("the connection must survive") {
            Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: msg, .. }) => {
                assert!(msg.contains(label), "names the knob: {msg}");
                assert!(msg.contains("grid"), "names the method that was selected: {msg}");
                for owner in owners {
                    assert!(msg.contains(owner), "names EVERY owner ({owner}): {msg}");
                }
            }
            other => panic!("{label} under grid must be refused, got {other:?}"),
        }
    }
    // …and the connection survives a refused request, like every other refusal on this daemon.
    write_frame(&mut stream, &Request::Ping).expect("write ping");
    assert_matches!(read_frame::<_, Response>(&mut stream), Ok(Response::Pong));
}

/// `--rank-by multi` needed no new wire field — the existing `rank_by` string could always carry it
/// — and was refused only because this daemon resolved it through `RankMetric::from_str_ci`, whose
/// four arms have no `multi`. It resolves now, and the report says so in its own `rank_by`.
#[test]
fn the_composite_ranking_is_served() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    write_frame(
        &mut stream,
        &Request::RunParamscanProfile {
            profile_toml: paramscan_profile(),
            rank_by: Some("multi".to_string()),
            search: None,
        },
    )
    .expect("write");
    match read_frame::<_, Response>(&mut stream).expect("read") {
        Response::ParamscanReport(report) => {
            let json = report.whole_text().expect("its document");
            assert!(json.contains("\"rank_by\":\"multi\""), "the answer names it: {json}");
        }
        other => panic!("expected ParamscanReport, got {other:?}"),
    }
}

/// A method named on a profile with NO grid table is refused by the table's own message — the same
/// sentence the local engine's own pre-flight produces. This is what makes `vike-trader`'s routing
/// change safe: sending such a run HERE is how it gets an answer, rather than silently becoming a
/// single backtest over `RunBacktest`.
#[test]
fn a_method_without_a_grid_is_refused_by_the_missing_table() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    write_frame(
        &mut stream,
        &Request::RunParamscanProfile {
            profile_toml: MINIMAL_BAR_PROFILE.to_string(),
            rank_by: None,
            search: Some(SearchSelectionWire {
                optimizer: Some("tpe".to_string()),
                ..SearchSelectionWire::default()
            }),
        },
    )
    .expect("write");
    match read_frame::<_, Response>(&mut stream).expect("read") {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: msg, .. }) => {
            assert!(msg.contains("[paramscan]"), "names the missing table: {msg}");
        }
        other => panic!("expected an error, got {other:?}"),
    }
}

/// The TWIN of the refusal above, one verb over: a profile that DECLARES a grid is refused by
/// `RunBacktest`, which runs one point, instead of being answered with a single backtest that
/// silently ignored the grid. The `[sweep]` spelling is the same table (a serde alias), so it is
/// refused too; an EMPTY table is no grid (`ProfileBacktest::is_paramscan`) and still runs.
#[test]
fn a_grid_profile_is_refused_by_the_single_backtest_verb() {
    let addr = spawn_server_with_a_bar();
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    for profile_toml in
        [paramscan_profile(), format!("{MINIMAL_BAR_PROFILE}\n[paramscan]\nsize = [1.0, 2.0]\n")]
    {
        write_frame(&mut stream, &Request::RunBacktest(profile_toml)).expect("write");
        match read_frame::<_, Response>(&mut stream).expect("the connection must survive") {
            Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: msg, .. }) => {
                assert!(msg.contains("[paramscan]"), "names the grid table: {msg}");
                assert!(msg.contains("RunParamscanProfile"), "names the verb that runs it: {msg}");
                assert!(msg.contains("run_sweep"), "names the MCP tool that runs it: {msg}");
            }
            other => panic!("a grid profile must be refused by RunBacktest, got {other:?}"),
        }
    }
    // An EMPTY grid table is no search: the verb runs it as the one backtest it always was.
    write_frame(
        &mut stream,
        &Request::RunBacktest(format!("{MINIMAL_BAR_PROFILE}\n[paramscan]\n")),
    )
    .expect("write");
    match read_frame::<_, Response>(&mut stream).expect("read") {
        Response::Report(report) => {
            let json = report.whole_text().expect("its document");
            let v: serde_json::Value = serde_json::from_str(&json).expect("report is JSON");
            assert!(v.get("rows").is_none(), "a TradingResults, not a ranked search: {json}");
        }
        other => panic!("an empty [paramscan] table is one backtest, got {other:?}"),
    }
}

/// The HANDSHAKE half: this daemon advertises the capability UNCONDITIONALLY, which is what lets a
/// client refuse locally instead of sending a frame an older peer would silently downgrade.
#[test]
fn the_backtesthub_advertises_the_search_capability() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let client = BacktesthubClient::connect(addr).expect("connect");
    assert!(
        client.features().iter().any(|f| f == FEATURE_SEARCH_METHOD),
        "{:?}",
        client.features()
    );
}

/// `RunStudy` is served by every daemon too: it reaches `vike-studio-core`'s real study runner, whose
/// FIRST step is parsing the recipe, so an unparsable recipe is answered with that runner's own clean
/// error (nothing is run and nothing is written) and the CONNECTION SURVIVES. This is the
/// replacement for the two tests that drove a stub `StudyRunFn` and an unmounted daemon's refusal —
/// both gone with the injected seam; the study itself is `vike-studio-core`'s own tests' business.
#[test]
fn a_study_with_an_unparsable_recipe_is_refused_by_the_real_runner_and_the_connection_survives() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut stream = std::net::TcpStream::connect(addr).expect("connect");
    write_frame(
        &mut stream,
        &Request::RunStudy(Box::new(StudyRunRequestWire {
            study: "cohort".to_string(),
            recipe_toml: "not = [valid".to_string(),
            from: "1".to_string(),
            to: "2".to_string(),
            ..StudyRunRequestWire::default()
        })),
    )
    .expect("write");
    match read_frame::<_, Response>(&mut stream).expect("the connection must survive") {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: msg, .. }) => {
            assert!(msg.contains("recipe TOML did not parse"), "the real runner's refusal: {msg}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    write_frame(&mut stream, &Request::Ping).expect("write ping");
    assert_matches!(read_frame::<_, Response>(&mut stream), Ok(Response::Pong));
}

/// THE ADVERTISEMENT: every backtesthub advertises the study capability beside the unconditional
/// search one (it was a MOUNT fact, conditional on a study runner being handed in, until the runner
/// became a direct call).
#[test]
fn every_daemon_advertises_the_study_capability() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let client = BacktesthubClient::connect(addr).expect("connect");
    assert!(client.features().iter().any(|f| f == FEATURE_STUDY), "{:?}", client.features());
    assert!(
        client.features().iter().any(|f| f == FEATURE_SEARCH_METHOD),
        "…and the search one, so this cannot pass by an empty list: {:?}",
        client.features()
    );
}

/// The server's studies and saved runs (studies run only on the server, the owner's ruling of
/// 2026-11-19): advertised on every daemon and answered over the real socket, and a run file this daemon
/// does not hold refused in words with the connection kept.
#[test]
fn every_daemon_serves_its_study_folder_and_its_runs() {
    let addr = spawn_server(vike_strategy_lab::stand_in);
    let mut client = BacktesthubClient::connect(addr).expect("connect");
    for feature in [FEATURE_STUDY_FILES, FEATURE_RUN_FILES] {
        assert!(
            client.features().iter().any(|f| f == feature),
            "{feature}: {:?}",
            client.features()
        );
    }
    let studies = client.list_studies().expect("the study folder is listed");
    assert!(!studies.root.is_empty(), "it names its folder");
    let runs = client.list_runs(0, 0).expect("the runs are paged");
    assert_eq!(runs.page_size, vike_backtesthub_client::study::RUNS_PAGE_SIZE);
    let refused = client
        .read_run_artifact("no-such-run", "a.csv", 0, 0)
        .expect_err("no such run")
        .to_string();
    assert!(!refused.is_empty());
    client.ping().expect("the connection survives the refusal");
}

/// **The REAL keyed backtesthub is the plane a backtest-plane Write key may sign toward** — and
/// the data plane is not what it answers as.
///
/// `vike_backtesthub_client::BacktesthubClient::connect_authed_on` refuses to sign unless the pre-auth
/// `Welcome` names the plane it was asked for, which it reads through
/// `vike_hub_protocol::plane::welcome_plane` against `BACKTEST_PLANE_SENTINEL`. This daemon's
/// `served_features` pushes that constant; this test is what keeps the two one fact rather than
/// two spellings, over a real socket: a server that stopped pushing it would refuse every keyed
/// Studio Run, and this reddens first. The keyed and the key-less daemon classify the same way: the
/// Studio feature strings change the list and must not change the
/// plane. The data daemon's mirror image is
/// `crates/vike-datahub/tests/default_build/plane_split.rs`'s
/// `against_the_real_keyed_datahub_a_backtesthub_login_opens_no_store_session`.
#[test]
fn a_keyed_backtesthub_is_the_plane_a_backtest_key_may_sign_toward() {
    use vike_backtesthub_client::proto::FEATURE_STUDY;
    use vike_hub_protocol::auth::{HubKeys, Scope};
    use vike_hub_protocol::plane::welcome_plane;

    let keys = || HubKeys::new(b"observe-placeholder".to_vec(), b"control-placeholder".to_vec());
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let served = keys();
    thread::spawn(move || {
        let _ = serve_authed(
            listener,
            store,
            StudyDirs::working_directory(),
            Some(served),
            SERVER_IDLE_READ_TIMEOUT,
        );
    });

    let client = BacktesthubClient::connect_authed_on(addr, &keys(), Scope::Write, Plane::Backtest)
        .expect("the backtesthub's Welcome must classify as the BACKTEST plane");
    assert_eq!(client.authenticated_scope(), Some(Scope::Write));
    assert_eq!(welcome_plane(client.features()), Some(Plane::Backtest), "{:?}", client.features());
    drop(client);

    let err = BacktesthubClient::connect_authed_on(addr, &keys(), Scope::Read, Plane::Data)
        .expect_err("asked for the DATA plane, the backtesthub must be refused");
    assert!(err.to_string().contains("backtesthub"), "{err}");

    // ...and the key-less daemon, which advertises the study runner, classifies the same way.
    let mounted = spawn_server(vike_strategy_lab::stand_in);
    let client = BacktesthubClient::connect(mounted).expect("connect");
    assert!(client.features().iter().any(|f| f == FEATURE_STUDY), "{:?}", client.features());
    assert_eq!(welcome_plane(client.features()), Some(Plane::Backtest), "{:?}", client.features());
}

/// Two `Ping`s PIPELINED in one write: the backtesthub's second `Pong` is written while its
/// first is still unacknowledged, and must not wait for this client's delayed ACK — the accepted
/// socket carries `TCP_NODELAY` (`vike_hub_protocol::frame::configure_hub_stream`).
/// `crates/vike-datahub/tests/default_build/wire_latency.rs`'s `back_to_back_answers_cost_no_delayed_ack` argues
/// the shape and the budget (half of Linux's 40 ms delayed-ACK floor per pair, two orders of
/// magnitude from both a stalling server and a healthy one); this is the same check on the other
/// daemon that speaks the datahub protocol.
#[test]
fn back_to_back_answers_cost_no_delayed_ack() {
    use std::io::Write;
    use std::time::{Duration, Instant};

    const PAIRS: u32 = 200;
    const BUDGET: Duration = Duration::from_millis(20 * PAIRS as u64);
    let pong = |s: &mut TcpStream| match read_frame::<_, Response>(s).expect("read") {
        Response::Pong => {}
        other => panic!("a Ping must be answered with Pong, got {other:?}"),
    };
    let mut s = TcpStream::connect(spawn_server(vike_strategy_lab::stand_in)).expect("connect");
    write_frame(&mut s, &Request::Ping).expect("write");
    pong(&mut s); // connection setup is not what this measures
    let mut two = Vec::new();
    write_frame(&mut two, &Request::Ping).expect("frame the first Ping");
    write_frame(&mut two, &Request::Ping).expect("frame the second Ping");
    let started = Instant::now();
    for _ in 0..PAIRS {
        s.write_all(&two).expect("write both requests in ONE write");
        pong(&mut s);
        pong(&mut s);
    }
    let took = started.elapsed();
    assert!(
        took < BUDGET,
        "{PAIRS} pipelined pairs took {took:?} (budget {BUDGET:?}): the backtesthub's second \
         answer is waiting for the client's delayed ACK of its first — the accepted socket is \
         missing TCP_NODELAY (vike_hub_protocol::frame::configure_hub_stream)"
    );
}

/// **A research-cloud user's request is read under its own cap** (`vike_hub_protocol::limits`'s
/// `NAMED_USER_REQUEST_MAX_LEN`, 2 MiB): a bigger frame closes the door's connection unanswered, before its body is
/// read or decoded, while the box's own `local` is still answered for the very same request. Before, a user's 64 MiB
/// request decoded to many times its size before its verb was judged. MUTATION PROOF: read the door's frames under
/// `MAX_FRAME_LEN` and the door's save is answered.
#[test]
fn a_cloud_users_request_past_its_frame_cap_closes_the_connection_unanswered() {
    use vike_hub_protocol::access::{ACCESSHUB_DEVICE, AccessEntry, AccessList, DeviceKey};
    use vike_hub_protocol::auth::{HubKeys, Scope};

    let project = live_project();
    let (door, _) = DeviceKey::generate().expect("a device key");
    let entry = AccessEntry {
        person: ACCESSHUB_DEVICE.person.into(),
        device: ACCESSHUB_DEVICE.device.into(),
        role: "backtester".into(),
        public_key: door.public_key().to_vec(),
        revoked: false,
    };
    let id = door.key_id();
    let list = AccessList::new(move |key_id| (key_id == id).then(|| entry.clone()));
    let addr = spawn_files_server_in(
        project.path(),
        owners_folder(project.path()),
        Some(files_keys().with_access(list)),
    );
    let big = format!("// {}\n", "x".repeat(3 * 1024 * 1024));
    let keys = HubKeys::of_device(door).acting_for("u42", None);
    let mut user =
        BacktesthubClient::connect_authed(addr, &keys, Scope::Write).expect("the door for u42");
    let answered = |result: Result<_, vike_hub_protocol::call::HubCallError>| match result {
        Ok(_) => true,
        Err(e) => e.to_string().contains("[backtest."),
    };
    assert!(!answered(user.save_strategy_file("big.rhai", &big)), "closed unanswered");
    assert!(!project.path().join("users/u42/strategies/big.rhai").exists(), "nothing was written");

    let mut own = control_client(project.path(), &owners_folder(project.path()));
    assert!(answered(own.save_strategy_file("big.rhai", &big)), "the owner's request is read");
}
