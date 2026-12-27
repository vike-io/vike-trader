//! The `Welcome` advertisement and decision 0112's two legs, with the real client as the peer.
//!
//! Drift register R5: what the daemon advertises is a fact about its BUILD, independent of any
//! venue's liveness. And the string discipline: a verb whose string is not advertised is refused BY
//! NAME - by the client locally (nothing sent) and, for a client that does not look, by the server on
//! a connection that survives.

use crate::{fake_lanes, harness};
use vike_gatewayhub::testkit::raw_peer;

use std::sync::{Arc, PoisonError};

use vike_data::source::{FundingRateSource, KlineSource, SourceError};
use vike_data::{DataClient, DataClientError, DataClientSink};
use vike_gatewayhub::rest::RestRosters;
use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub_client::catalog::CatalogProviderGateway;
use vike_gatewayhub_client::client::GatewayClient;
use vike_gatewayhub_client::credential::credential_presence;
use vike_gatewayhub_client::history::{FundingRateSourceGateway, GatewayTicks, KlineSourceGateway};
use vike_gatewayhub_client::opener::StreamOpenerGateway;
use vike_gatewayhub_client::options::GatewayOptions;
use vike_gatewayhub_client::proto::{
    OptionsCall, OptionsFeedSpec, Request, Response, advertised_credentialed_data_venues,
};
use vike_gatewayhub_client::resolve::SymbolResolverGateway;
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::features::advertised_market_data_venues;
use vike_market_stream::market::DataClientStream;
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::CredentialPresence;
use vike_venues::{BudgetCounter, BudgetScope};

use fake_lanes::{FakeData, FakeRest};
use harness::{Harness, test_keys};
use raw_peer::Raw;
use vike_marketdata::Symbol;
use vike_model::InstrumentKey;

/// A sink that discards everything: these tests look at the handshake, not the data.
struct Noop;

impl DataClientSink for Noop {
    fn seed_bars(&self, _k: vike_model::SeriesKey, _b: Vec<Bar>) {}
    fn close_bar(&self, _k: vike_model::SeriesKey, _b: Bar) {}
    fn forming_bar(&self, _k: vike_model::SeriesKey, _b: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _p: f64, _t: i64) {}
    fn quote(&self, _: InstrumentKey, _q: TickQuote) {}
    fn trade(&self, _: InstrumentKey, _t: TickTrade) {}
    fn book(&self, _: InstrumentKey, _b: Arc<L2Book>) {}
}

fn features_of(h: &Harness) -> Vec<String> {
    Raw::open(h.addr, &test_keys(), Scope::Read).features.clone()
}

fn bare(facts: RestRosters) -> Harness {
    Harness::start_with(
        FakeData::new(&["binance"]),
        FakeRest::new(facts),
        ServerConfig::PRODUCTION,
        test_keys(),
    )
}

#[test]
fn the_welcome_is_exactly_what_the_lanes_declare() {
    let h = Harness::start();
    let want: Vec<String> = [
        "gatewayhub",
        "gateway_data",
        "stream_class",
        "stream_funding",
        "stream_bar_fill",
        "gateway_fetch",
        "gateway_fetch_progress",
        "gateway_fetch_cancel",
        "gateway_fetch_credentialed",
        "gateway_ticks",
        "gateway_catalog",
        "gateway_options",
        "gateway_options_listing",
        "gateway_option_trades",
        "gateway_family",
        "gateway_market_rules",
        "gateway_market_rules_series",
        "gateway_presence",
        "gateway_status",
        "daemon_status",
        "wire_msgpack",
        "market_data_venue=binance",
        "market_data_venue=polymarket",
        "credentialed_data_venue=oanda",
        "refusal_frame",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    let got = features_of(&h);
    assert_eq!(got, want);
    assert_eq!(
        advertised_market_data_venues(&got),
        vec!["binance".to_string(), "polymarket".to_string()]
    );
    assert_eq!(advertised_credentialed_data_venues(&got), vec!["oanda".to_string()]);
}

/// **R5.** The advertisement does not move with a venue's health, a failing lane or load.
#[test]
fn the_advertisement_is_independent_of_lane_liveness() {
    let h = Harness::start();
    let before = features_of(&h);
    h.data.set_up(false);
    h.rest.set_fetch(|_, _, _, _| Err(SourceError::Fetch("the venue is unreachable".into())));
    h.rest.set_presence("oanda", CredentialPresence::Unreadable);
    // Make the data lane fail for real: an open that is refused.
    let mut client =
        DataClientStream::new(StreamOpenerGateway::new(h.link()), "binance", Arc::new(Noop))
            .expect("client");
    assert!(client.subscribe_quotes(Symbol::new("BTCUSDT")).is_err());
    assert!(KlineSourceGateway::new(h.link(), "binance").fetch("BTCUSDT", "1m", 0, 1).is_err());
    let after = features_of(&h);
    assert_eq!(before, after, "the Welcome followed a venue's liveness");
}

#[test]
fn a_lane_the_build_lacks_is_refused_by_the_client_naming_the_string_before_anything_is_sent() {
    let h = bare(RestRosters { klines: vec!["binance".into()], ..RestRosters::default() });
    let link = h.link();
    let text = GatewayTicks::new(link.clone())
        .fetch_quotes_range("EURUSD", 0, 1, None)
        .expect_err("no ticks");
    assert!(text.contains("\"gateway_ticks\""), "{text}");

    let err = CatalogProviderGateway::open(link.clone(), "binance").expect_err("no catalog");
    assert!(err.0.text().contains("\"gateway_catalog\""), "{}", err.0);

    match KlineSourceGateway::credentialed(link.clone(), "oanda").fetch("EUR_USD", "S5", 0, 1) {
        Err(SourceError::Fetch(text)) => {
            assert!(text.text().contains("\"gateway_fetch_credentialed\""), "{text}");
        }
        other => panic!("{other:?}"),
    }
    match FundingRateSourceGateway::new(link.clone(), "binance").fetch("BTCUSDT", 0, 1) {
        Err(SourceError::Fetch(text)) => {
            assert!(
                text.text().contains("\"gateway_fetch\"") || text.text().contains("funding"),
                "{text}"
            )
        }
        other => panic!("{other:?}"),
    }
    let err = GatewayOptions::new(link.clone()).list_underlyings().expect_err("no options");
    assert!(err.contains("\"gateway_options\""), "{err}");

    let mut family = SymbolResolverGateway::new(link.clone(), "btc-updown-5m").expect("grammar");
    let err = vike_data::live::SymbolResolver::desired(&mut family, 0).expect_err("no family");
    assert!(err.contains("\"gateway_family\""), "{err}");

    // A presence word for a daemon that does not serve the verb is `NotChecked`, never `Absent`.
    assert_eq!(credential_presence(&link, "oanda"), CredentialPresence::NotChecked);

    // The stream lane IS served for binance only: another venue is refused naming `market_data_venue=`.
    let mut client = DataClientStream::new(StreamOpenerGateway::new(link), "okx", Arc::new(Noop))
        .expect("client");
    match client.subscribe_quotes(Symbol::new("BTCUSDT")) {
        Err(DataClientError::NotNow(text)) => {
            assert!(text.text().contains("market_data_venue=okx"), "{text}")
        }
        other => panic!("{other:?}"),
    }
    assert!(h.rest.fetches.lock().unwrap_or_else(PoisonError::into_inner).is_empty());
}

/// The server's own leg, for a peer that does not look at the Welcome: a positional `Error` naming the
/// string, on a connection that survives each refusal.
#[test]
fn a_verb_the_build_does_not_serve_is_a_positional_error_naming_the_string() {
    let h = bare(RestRosters::default());
    let mut raw = Raw::open(h.addr, &test_keys(), Scope::Read);
    let cases: Vec<(Request, &str)> = vec![
        (Request::CatalogDescribe { venue: "binance".into() }, "\"gateway_catalog\""),
        (Request::OptionsRest { call: OptionsCall::Underlyings }, "\"gateway_options\""),
        (
            Request::ResolveFamily {
                venue: "polymarket".into(),
                family: "btc-updown-5m".into(),
                now_ms: 0,
            },
            "\"gateway_family\"",
        ),
        (Request::CredentialPresence { venue: "oanda".into() }, "\"gateway_presence\""),
        (
            Request::OptionsFeedOpen {
                feed: OptionsFeedSpec::MarkPrice { indexes: vec!["btc_usd".into()] },
            },
            "\"gateway_options\"",
        ),
    ];
    for (request, string) in cases {
        raw.send(&request);
        match raw.recv::<Response>() {
            Response::Error(text) => assert!(text.contains(string), "{text}"),
            other => panic!("{other:?}"),
        }
    }
    raw.send(&Request::Ping);
    assert!(matches!(raw.recv::<Response>(), Response::Pong), "a refusal closed the connection");
}

#[test]
fn the_status_report_names_the_venues_and_counts_the_connections() {
    let h = Harness::start();
    h.rest.set_budget(vec![BudgetCounter {
        venue: vike_model::Venue::Binance,
        host: "spot".into(),
        scope: BudgetScope::Ip,
        class: "bulk".into(),
        used: 12,
        cap: 6000,
        window_ms: 60_000,
        would_throttle: 0,
    }]);
    let mut client = GatewayClient::connect(&h.link(), Scope::Read).expect("connect");
    let report = client.status().expect("status");
    assert_eq!(report.market_data_venues, vec!["binance".to_string(), "polymarket".to_string()]);
    assert_eq!(report.credentialed_data_venues, vec!["oanda".to_string()]);
    assert!(report.connections >= 1);
    assert_ne!(report.epoch, 0);
    assert!(report.started_ms > 0);
    assert_eq!(report.budget.len(), 1);
    assert_eq!(report.budget[0].used, 12);
    // The epoch is stable across calls and connections (it identifies the process).
    let mut again = GatewayClient::connect(&h.link(), Scope::Read).expect("connect");
    assert_eq!(again.status().expect("status").epoch, report.epoch);
}

#[test]
fn the_status_counts_live_work_while_it_runs() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let h = Harness::start();
    let release = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&release);
    h.rest.set_fetch(move |_, _, _, _| {
        while !gate.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Ok(vike_gatewayhub_client::proto::FetchRows::Bars(Vec::new()))
    });
    let mut stream = Raw::open(h.addr, &test_keys(), Scope::Read);
    stream.open_stream("binance");
    let mut fetch = Raw::open(h.addr, &test_keys(), Scope::Write);
    fetch.send(&Request::Fetch {
        rid: 1,
        what: vike_gatewayhub_client::proto::FetchWhat::Klines {
            venue: "binance".into(),
            symbol: "BTCUSDT".into(),
            interval: "1m".into(),
            start_ms: 0,
            end_ms: 1,
        },
    });
    assert!(matches!(fetch.recv::<Response>(), Response::FetchProgress(_)));
    let mut probe = GatewayClient::connect(&h.link(), Scope::Read).expect("connect");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let report = loop {
        let report = probe.status().expect("status");
        if (report.stream_sessions, report.fetches_running) == (1, 1) {
            break report;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the status never showed the work: {report:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(report.connections >= 3);
    release.store(true, Ordering::SeqCst);
}

/// The tradehub's single-session and credentialed trading venues stay on the tradehub in wave 1: a
/// daemon built from the registry advertises none of them and refuses every verb for them, by name.
#[test]
fn a_daemon_built_from_the_registry_serves_no_single_session_venue() {
    use vike_gatewayhub_client::proto::FetchWhat;
    let h = Harness::start_from_registry();
    let features = features_of(&h);
    let mut read = Raw::open(h.addr, &test_keys(), Scope::Read);
    let mut write = Raw::open(h.addr, &test_keys(), Scope::Write);
    // `ig` and `ctrader` left this list with decision 0194: each has ONE door now, the credentialed history lane (the next tests).
    for venue in ["ibkr", "alpaca"] {
        assert!(!features.iter().any(|f| f.ends_with(venue)), "`{venue}` is advertised");
        let typed = vike_model::Venue::from_word(venue).expect("a venue");
        read.send(&Request::DataOpen { venue: typed, network: None });
        assert!(matches!(read.recv::<Response>(), Response::Error(t) if t.contains(venue)));
        read.send(&Request::CatalogDescribe { venue: venue.into() });
        assert!(matches!(read.recv::<Response>(), Response::Error(t) if t.contains(venue)));
        read.send(&Request::ResolveFamily { venue: venue.into(), family: "x".into(), now_ms: 0 });
        assert!(matches!(read.recv::<Response>(), Response::Error(t) if t.contains(venue)));
        let lanes = [
            FetchWhat::Klines {
                venue: venue.into(),
                symbol: "X".into(),
                interval: "1m".into(),
                start_ms: 0,
                end_ms: 1,
            },
            FetchWhat::Funding { venue: venue.into(), symbol: "X".into(), start_ms: 0, end_ms: 1 },
            FetchWhat::Ticks { venue: venue.into(), symbol: "X".into(), start_ms: 0, end_ms: 1 },
            FetchWhat::CatalogList { venue: venue.into() },
            FetchWhat::CatalogSearch {
                venue: venue.into(),
                query: "x".into(),
                tab: None,
                filter_venue: None,
            },
        ];
        for what in lanes {
            // The window lanes need the Write scope (they would meet the scope refusal on a Read
            // connection before the roster); the catalog lanes are Read.
            let conn = if matches!(
                what,
                FetchWhat::Klines { .. } | FetchWhat::Funding { .. } | FetchWhat::Ticks { .. }
            ) {
                &mut write
            } else {
                &mut read
            };
            conn.send(&Request::Fetch { rid: 1, what });
            match conn.recv::<Response>() {
                Response::FetchFailed { failure: SourceError::Refused(t), .. } => {
                    assert!(t.text().contains(venue), "{t}");
                }
                other => panic!("`{venue}`: {other:?}"),
            }
        }
        write.send(&Request::FetchCredentialed {
            rid: 1,
            what: FetchWhat::Klines {
                venue: venue.into(),
                symbol: "X".into(),
                interval: "S5".into(),
                start_ms: 0,
                end_ms: 1,
            },
        });
        assert!(matches!(
            write.recv::<Response>(),
            Response::FetchFailed { failure: SourceError::Refused(_), .. }
        ));
    }
    assert!(
        h.rest.fetches.lock().unwrap_or_else(PoisonError::into_inner).is_empty(),
        "the lane was asked about a venue no roster serves"
    );
    assert_eq!(h.data.opened(), 0, "a venue client was built for a venue no roster serves");
}

/// **IG has ONE history door on a daemon built from the registry: the credentialed history lane** (decision
/// 0194). `credentialed_data_venue=ig` is advertised and nothing else ends in `ig`; every other lane refuses it by name
/// exactly as it refuses the venues above (streams, a rolling family, and the keyless window lanes, which a
/// credentialed venue must never be reachable through); and the credentialed verb is the one request the roster
/// lets through to the lane. Since 2026-11-16 its instrument LIST is served too, read over the session a running
/// demo account's facts hold (decision 0062, amended), so the catalog's two fetches are that lane's to answer.
#[test]
fn ig_is_served_on_the_credentialed_history_lane_alone() {
    one_door_on_the_credentialed_history_lane("ig", "CS.D.EURUSD.MINI.IP", true);
}

/// **cTrader has the same ONE history door** (decision 0194's cTrader block): `credentialed_data_venue=ctrader`, and
/// the trading session's `cs_venue=` stays unadvertised on this daemon, so nothing else ends in `ctrader`. Since
/// 2026-11-13 its instrument LIST is served too, from the list a running account's symbol facts already read
/// (decision 0062's decision 3 as amended: the catalog lane's held list), so the catalog's two fetches are that
/// lane's to answer and are not refused at this door.
#[test]
fn ctrader_is_served_on_the_credentialed_history_lane_alone() {
    one_door_on_the_credentialed_history_lane("ctrader", "EURUSD", true);
}

fn one_door_on_the_credentialed_history_lane(venue: &str, symbol: &str, held_list: bool) {
    use vike_gatewayhub_client::proto::FetchWhat;
    let h = Harness::start_from_registry();
    let features = features_of(&h);
    let advertised: Vec<&str> =
        features.iter().map(String::as_str).filter(|f| f.ends_with(venue)).collect();
    assert_eq!(
        advertised,
        [format!("credentialed_data_venue={venue}")],
        "{venue} has one door: {features:?}"
    );
    let mut read = Raw::open(h.addr, &test_keys(), Scope::Read);
    let mut write = Raw::open(h.addr, &test_keys(), Scope::Write);
    let typed = vike_model::Venue::from_word(venue).expect("a venue");
    read.send(&Request::DataOpen { venue: typed, network: None });
    assert!(matches!(read.recv::<Response>(), Response::Error(t) if t.contains(venue)));
    read.send(&Request::CatalogDescribe { venue: venue.into() });
    assert!(matches!(read.recv::<Response>(), Response::Error(t) if t.contains(venue)));
    read.send(&Request::ResolveFamily { venue: venue.into(), family: "x".into(), now_ms: 0 });
    assert!(matches!(read.recv::<Response>(), Response::Error(t) if t.contains(venue)));
    for what in [
        FetchWhat::Klines {
            venue: venue.into(),
            symbol: "X".into(),
            interval: "1m".into(),
            start_ms: 0,
            end_ms: 1,
        },
        FetchWhat::Funding { venue: venue.into(), symbol: "X".into(), start_ms: 0, end_ms: 1 },
        FetchWhat::Ticks { venue: venue.into(), symbol: "X".into(), start_ms: 0, end_ms: 1 },
    ] {
        write.send(&Request::Fetch { rid: 1, what });
        match write.recv::<Response>() {
            Response::FetchFailed { failure: SourceError::Refused(t), .. } => {
                assert!(t.text().contains(venue), "{t}");
            }
            other => panic!("`{venue}`: {other:?}"),
        }
    }
    // The catalog's two fetches are Read-scope: refused by name on a Read connection, as the venues above, unless
    // the venue's list is a held one (the catalog lane answers it).
    let catalog = [
        FetchWhat::CatalogList { venue: venue.into() },
        FetchWhat::CatalogSearch {
            venue: venue.into(),
            query: "x".into(),
            tab: None,
            filter_venue: None,
        },
    ];
    for what in catalog.into_iter().filter(|_| !held_list) {
        read.send(&Request::Fetch { rid: 1, what });
        match read.recv::<Response>() {
            Response::FetchFailed { failure: SourceError::Refused(t), .. } => {
                assert!(t.text().contains(venue), "{t}");
            }
            other => panic!("`{venue}`: {other:?}"),
        }
    }
    assert!(
        h.rest.fetches.lock().unwrap_or_else(PoisonError::into_inner).is_empty(),
        "a keyless lane was asked about {venue}"
    );
    assert_eq!(h.data.opened(), 0, "a venue client was built for {venue}");

    // The credentialed verb is the one door: the roster lets it through to the lane.
    write.send(&Request::FetchCredentialed {
        rid: 2,
        what: FetchWhat::Klines {
            venue: venue.into(),
            symbol: symbol.into(),
            interval: "1h".into(),
            start_ms: 0,
            end_ms: 1,
        },
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while h.rest.fetches.lock().unwrap_or_else(PoisonError::into_inner).is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the credentialed verb never reached the lane"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        *h.rest.fetches.lock().unwrap_or_else(PoisonError::into_inner),
        ["klines (credentialed)"],
        "exactly the credentialed verb reached the lane"
    );
}
