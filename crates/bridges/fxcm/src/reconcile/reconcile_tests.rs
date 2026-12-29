//! Tests of the reconcile client: the field helpers, the no-shim gate, the request port, the admitted pairs, the fill stamp.

use super::*;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

use crate::account::quote_rate::PropertiesRead;
use crate::account::reads::SessionReads;
use crate::refusals::FaultFxcmSession;
use crate::transport::sys::FxcmError;

// Inline sanity for the tiny helpers; the exhaustive body-parsing coverage (synthetic JSON per
// table) lives in `tests/fxcm_reconcile_parse.rs`, mirroring the oanda/ig recon parse tests.

#[test]
fn side_of_reads_the_buysell_code() {
    assert_eq!(side_of("B"), 1);
    assert_eq!(side_of("S"), -1);
    assert_eq!(side_of("s"), -1, "case-insensitive, matching the exec fill lane");
    assert_eq!(side_of(""), 1, "absent/unknown → the conservative buy default, never panics");
}

#[test]
fn order_type_normalizes() {
    assert_eq!(normalize_order_type("LE"), OrderType::Limit);
    assert_eq!(normalize_order_type("L"), OrderType::Limit);
    assert_eq!(normalize_order_type("SE"), OrderType::Stop);
    assert_eq!(normalize_order_type("S"), OrderType::Stop);
    assert_eq!(normalize_order_type("STE"), OrderType::Stop);
    assert_eq!(
        normalize_order_type("OM"),
        OrderType::Unrecognized("om".into()),
        "unknown code → lower-cased as-is"
    );
}

#[test]
fn order_status_normalizes_working_to_accepted() {
    for working in ["W", "P", "I", "Q", "U", "D"] {
        assert_eq!(normalize_order_status(working), OrderStatus::Accepted, "{working}");
    }
    assert_eq!(normalize_order_status("F"), OrderStatus::Filled);
    assert_eq!(normalize_order_status("C"), OrderStatus::Canceled);
    assert_eq!(normalize_order_status("R"), OrderStatus::Rejected);
    assert_eq!(normalize_order_status("whatever"), OrderStatus::Accepted, "unknown → live");
}

#[test]
fn matches_symbol_reverse_maps_the_instrument() {
    assert!(matches_symbol("EUR/USD", "EURUSD"));
    assert!(matches_symbol("XAU/USD", "XAUUSD"));
    assert!(matches_symbol("USOil", "USOIL.CFD"), "the row's own spelling, case kept");
    assert!(!matches_symbol("GBP/USD", "EURUSD"));
    assert!(!matches_symbol("xau/usd", "XAUUSD"), "no row is spelled so");
}

// The no-shim live gate: `connect` spawns a session thread whose login returns `Unavailable`,
// so the balance probe fails and the factory returns `None`. Every CI box is this box, so CI
// exercises the connect→None graceful-degradation path.
//
// ⚠ The skip used to be `#[cfg(not(fcsdk))]` — a COMPILE-time gate, so on the one box with the
// SDK staged this test did not exist. It is a runtime check now, for the same reason everything
// else in this crate is: whether the SDK is reachable is a property of the box the test RUNS
// on. On a box that HAS the shim this would attempt a live login (credentials, network), which
// is `crates/bridges/fxcm/tests/fxcm_smokes/fxcm_reconcile_smoke.rs`'s job and not a unit test's.
#[test]
fn connect_returns_none_without_the_sdk() {
    if crate::sdk_available() {
        return;
    }
    let config = FxcmConfig {
        user: "u".into(),
        password: vike_model::secret::Secret::new("p".into()),
        url: "http://localhost".into(),
        connection: "Demo".into(),
        fx_clock: None,
    };
    let table = vike_order_sessions::test_support::table();
    assert!(ReconcileClientFxcm::connect(&config, "EURUSD", Arc::clone(&table)).is_none());
    assert!(recon_client(&config, "EURUSD", &table).is_none());
    // ...and a box with no shim is not redialled: the loader's answer is cached for the process.
    assert!(reconcile_client_redialing_for(&config, "EURUSD", "", &table).0.is_none());
}

// ---- the request port against a session thread the test scripts (finding 5 of the second review) --------

/// A port whose far end the TEST holds: with the receiver alive and never served it is a MUTE session
/// (a thread stuck in a call into the venue's library answers nothing, and its queue still accepts).
fn mute_port() -> (Port, Receiver<Request>) {
    let (tx, rx) = mpsc::channel();
    (Port { tx: Mutex::new(Some(tx)) }, rx)
}

/// **A mute session costs the facts asker its deadline, not for ever** (`Port::query` used to wait on
/// `recv()`), and says so in words that make no claim about the answer.
#[test]
fn a_mute_session_costs_the_asker_its_deadline_and_not_for_ever() {
    let (port, _held) = mute_port();
    let started = Instant::now();
    let why = port.ask_within(Query::Offers, Duration::from_millis(60)).err().expect("a timeout");
    assert_eq!(why, FaultFxcmSession::Unanswered { seconds: 0 }, "{why}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

/// **An Offers read carries its kind to the start** (`crate::adapter`'s `mount_value`): a session that did not
/// answer in time and a refresh FXCM did not answer inside the shim's wait (`-8`) are `Timeout`, which the start
/// turns into `Unreachable`; a refresh the venue failed (`-6`) and a session that is gone are `Unknown`, which parks.
#[test]
fn an_offers_read_carries_its_kind_to_the_start() {
    let (port, _held) = mute_port();
    let (kind, why) =
        port.ask(Query::Offers, Some(Duration::from_millis(60))).err().expect("a timeout");
    assert_eq!(kind, ErrorKind::Timeout, "{why}");

    let (port, rx) = mute_port();
    let mut codes = [-8, -6].into_iter();
    let server = std::thread::spawn(move || {
        serve(&rx, |_| {
            let code = codes.next().expect("two reads");
            Ok(Reply::Failed(FxcmError::Native { code, message: "words".to_string() }))
        });
    });
    assert!(matches!(port.offers_with_kind(), Err((ErrorKind::Timeout, _))));
    assert!(matches!(port.offers_with_kind(), Err((ErrorKind::Unknown, _))));
    port.close();
    server.join().expect("the thread leaves once the port is closed");

    let (port, held) = mute_port();
    drop(held); // the session thread is gone
    let (kind, why) = port.offers_with_kind().expect_err("nobody to answer");
    assert_eq!(kind, ErrorKind::Unknown, "{why}");
    assert_eq!(why, FaultFxcmSession::ThreadGone.to_string());
}

/// The facts lane's reads on a mute session end as an ASK THAT WAS NOT ANSWERED: for the account's currency
/// that is [`PropertiesRead::Failed`] (nothing is assumed), never the API's silence.
#[test]
fn a_port_with_no_session_behind_it_is_unanswered_not_silent() {
    let (port, held) = mute_port();
    drop(held); // the session thread is gone
    assert!(matches!(port.system_properties(), PropertiesRead::Failed(_)));
    assert_eq!(port.offers().unwrap_err(), FaultFxcmSession::ThreadGone.to_string());
    port.close();
    assert!(matches!(port.system_properties(), PropertiesRead::Failed(_)));
}

/// A served session still answers, through both the deadline-less path (the probe and the reconcile
/// passes) and the facts path, and a read the session reports as FAILED stays the API's word (the inner
/// result), distinct from "nobody answered".
#[test]
fn a_served_session_answers_both_paths_and_keeps_a_failed_read_apart() {
    let (port, rx) = mute_port();
    let server = std::thread::spawn(move || {
        serve(&rx, |query| match query {
            Query::Balance => Ok(Reply::Balance(1.5)),
            Query::SystemProperties => Err("no login rules".to_string()),
            _ => Ok(Reply::Json("[]".to_string())),
        });
    });
    assert!(matches!(port.query(Query::Balance), Ok(Reply::Balance(b)) if (b - 1.5).abs() < 1e-12));
    assert!(matches!(
        port.ask_within(Query::Offers, Duration::from_secs(10)),
        Ok(Ok(Reply::Json(body))) if body == "[]"
    ));
    assert!(
        matches!(port.system_properties(), PropertiesRead::Unreadable(why) if why == "no login rules"),
        "the venue's library failed the read: that is the API's silence, not a missing answer"
    );
    port.close();
    server.join().expect("the thread leaves once the port is closed");
}

/// **A request nobody waits for any more is skipped**, so a session thread that comes back from a stuck
/// call does not spend a venue refresh on every ask that timed out meanwhile.
#[test]
fn the_session_thread_skips_a_request_whose_asker_gave_up() {
    let (tx, rx) = mpsc::channel();
    let (stale_tx, stale_rx) = mpsc::channel();
    let (live_tx, live_rx) = mpsc::channel();
    tx.send(Request { query: Query::Offers, reply: stale_tx, expires: Some(Instant::now()) })
        .unwrap();
    tx.send(Request { query: Query::Balance, reply: live_tx, expires: None }).unwrap();
    drop(tx);
    let mut served = 0;
    serve(&rx, |_| {
        served += 1;
        Ok(Reply::Balance(2.0))
    });
    assert_eq!(served, 1, "only the request somebody still waits for reaches the venue");
    assert!(stale_rx.try_recv().is_err(), "the expired one was dropped unanswered");
    assert!(live_rx.try_recv().expect("answered").is_ok());
}

// ---- the admitted pairs (any-symbol, decision 0173): a client over a session the test scripts ------------
//
// DOCS-SHAPED tables (the shapes `fixtures` in `tests/fxcm_reconcile_parse.rs` use); nothing here has met a
// ForexConnect session.

fn order_row(order_id: &str, instrument: &str, buysell: &str, amount: f64) -> Value {
    serde_json::json!({
        "order_id": order_id, "instrument": instrument, "buysell": buysell, "type": "LE",
        "amount": amount, "status": "W"
    })
}

fn trade_row(trade_id: &str, instrument: &str, buysell: &str, amount: f64, rate: f64) -> Value {
    serde_json::json!({
        "trade_id": trade_id, "order_id": format!("o-{trade_id}"), "instrument": instrument,
        "buysell": buysell, "amount": amount, "open_rate": rate, "commission": 0.0
    })
}

/// 2026-10-26 12:00 UTC as an OLE date, the open time the scripted open-trades read states.
const OPENED_OLE: f64 = 46_321.5;
/// [`OPENED_OLE`] in epoch ms.
const OPENED_MS: i64 = 1_793_016_000_000;

/// A reconcile client mounted on `symbol` over a scripted session: the Orders and Trades tables it answers
/// (`None` = the read FAILS with the venue's words), the open trades (with [`OPENED_OLE`]) as the Trades rows,
/// the Balance probe answered.
fn client_over(
    symbol: &str,
    orders: Option<Vec<Value>>,
    trades: Option<Vec<Value>>,
) -> ReconcileClientFxcm {
    client_timing(symbol, orders, trades, true)
}

/// `trades` as `forex_connect_open_trades` writes them, each opened at [`OPENED_OLE`].
fn opened(trades: &[Value]) -> String {
    let row = |t: &Value| {
        serde_json::json!({
            "trade_id": t["trade_id"], "instrument": t["instrument"], "buysell": t["buysell"],
            "amount": t["amount"].as_f64().unwrap_or(0.0) as i64, "open_time": OPENED_OLE
        })
    };
    Value::Array(trades.iter().map(row).collect()).to_string()
}

/// [`client_over`] whose open-trades read FAILS when `open_times` is false.
fn client_timing(
    symbol: &str,
    orders: Option<Vec<Value>>,
    trades: Option<Vec<Value>>,
    open_times: bool,
) -> ReconcileClientFxcm {
    let (port, rx) = mute_port();
    let server = std::thread::spawn(move || {
        serve(&rx, |query| match query {
            Query::Orders => orders
                .as_ref()
                .map(|rows| Reply::Json(Value::Array(rows.clone()).to_string()))
                .ok_or_else(|| "the Orders refresh failed".to_string()),
            Query::Trades => trades
                .as_ref()
                .map(|rows| Reply::Json(Value::Array(rows.clone()).to_string()))
                .ok_or_else(|| "the Trades refresh failed".to_string()),
            Query::OpenTrades => trades
                .as_ref()
                .filter(|_| open_times)
                .map(|rows| Reply::Json(opened(rows)))
                .ok_or_else(|| "the open trades refresh failed".to_string()),
            Query::Balance => Ok(Reply::Balance(1000.0)),
            Query::SystemProperties | Query::Offers => Ok(Reply::Json("[]".to_string())),
            Query::Subscribe(_) => Ok(Reply::Subscribed(Ok(()))),
        });
    });
    ReconcileClientFxcm {
        port: Arc::new(port),
        session: Some(server),
        symbol: symbol.to_string(),
        registered: None,
        admitted: ReconcileAdmittedSymbols::default(),
        sessions: vike_order_sessions::test_support::table(),
    }
}

fn symbols_of<T>(rows: &[T], symbol: impl Fn(&T) -> String) -> Vec<String> {
    let mut out: Vec<String> = rows.iter().map(symbol).collect();
    out.sort();
    out
}

/// **Every pass reads the pairs the engine admitted, with the mounted one** (the review's F-2): the Orders and
/// Trades tables are whole-account snapshots, so one read serves every symbol and each told symbol is parsed
/// out of it. Before this the client read the mounted symbol only, so a lost-reply market order or a restart on
/// an admitted pair left the engine flat while the venue held the position.
#[test]
fn every_pass_reads_the_admitted_pairs_beside_the_mounted_one() {
    let client = client_over(
        "EURUSD",
        Some(vec![
            order_row("o1", "EUR/USD", "B", 1000.0),
            order_row("o2", "USD/JPY", "S", 2000.0),
            order_row("o3", "GBP/USD", "B", 3000.0),
        ]),
        Some(vec![
            trade_row("t1", "EUR/USD", "B", 1000.0, 1.10),
            trade_row("t2", "USD/JPY", "S", 3000.0, 150.0),
            trade_row("t3", "USD/JPY", "S", 1000.0, 151.0),
        ]),
    );
    assert_eq!(client.admitted_symbols(), Some(Vec::new()), "a claim, and 'told nothing' is one");
    let orders = client.fetch_order_status_reports(0).expect("orders");
    assert_eq!(
        symbols_of(&orders, |o| o.symbol.to_string()),
        ["EURUSD"],
        "nothing admitted: the mounted pair only"
    );

    client.admit_symbol("usdjpy");
    client.admit_symbol("USDJPY"); // idempotent
    client.admit_symbol("EURUSD"); // the mounted pair is always read: not a second place
    assert_eq!(client.admitted_symbols(), Some(vec!["USDJPY".to_string()]));

    let orders = client.fetch_order_status_reports(0).expect("orders");
    assert_eq!(
        symbols_of(&orders, |o| o.symbol.to_string()),
        ["EURUSD", "USDJPY"],
        "GBPUSD was never told"
    );
    let fills = client.fetch_fill_reports(0).expect("fills");
    assert_eq!(symbols_of(&fills, |f| f.symbol.to_string()), ["EURUSD", "USDJPY", "USDJPY"]);
    let positions = client.fetch_position_status_reports().expect("positions");
    assert_eq!(
        symbols_of(&positions, |p| p.symbol.to_string()),
        ["EURUSD", "USDJPY"],
        "one NET row per pair"
    );
    let yen = positions.iter().find(|p| p.symbol == "USDJPY").expect("the admitted pair's row");
    assert!((yen.qty - -4000.0).abs() < 1e-9, "two short trades net to -4000: {}", yen.qty);
    assert!((yen.average_price - (3000.0 * 150.0 + 1000.0 * 151.0) / 4000.0).abs() < 1e-9);
}

/// An admitted pair with NO open trade still gets its FLAT row: `recon::diff` needs the row PRESENT to see a
/// stale local position the venue has since closed (the mounted pair's rule, now every told pair's).
#[test]
fn an_admitted_pair_with_no_open_trade_reports_flat() {
    let client = client_over("EURUSD", Some(Vec::new()), Some(Vec::new()));
    client.admit_symbol("USDJPY");
    let positions = client.fetch_position_status_reports().expect("positions");
    assert_eq!(symbols_of(&positions, |p| p.symbol.to_string()), ["EURUSD", "USDJPY"]);
    assert!(positions.iter().all(|p| p.qty == 0.0), "{positions:?}");
}

/// The restore planner reads an order a SUCCESSFUL report lacks as gone, so a failed read of the table fails
/// the whole fetch (never a report that silently omits the admitted pairs), and the list it claims is unchanged.
#[test]
fn a_failed_read_fails_the_whole_fetch_whatever_was_admitted() {
    let client = client_over("EURUSD", None, None);
    client.admit_symbol("USDJPY");
    assert!(client.fetch_order_status_reports(0).unwrap_err().contains("Orders refresh failed"));
    assert!(client.fetch_fill_reports(0).unwrap_err().contains("Trades refresh failed"));
    assert!(client.fetch_position_status_reports().is_err());
    assert_eq!(client.admitted_symbols(), Some(vec!["USDJPY".to_string()]));
}

// ---- the fill row's stamp: the trade's open time, in epoch ms, or no row ----------------------------------

/// **Each fill row is stamped with its trade's OPEN time in epoch ms**, joined in from the open-trades read: a
/// confirmed `MissingFill` books its fill at this stamp (it used to be `0`, 1970).
#[test]
fn a_fill_row_is_stamped_with_its_trades_open_time_in_epoch_ms() {
    let client = client_over(
        "EURUSD",
        Some(Vec::new()),
        Some(vec![trade_row("t1", "EUR/USD", "B", 1000.0, 1.1)]),
    );
    let fills = client.fetch_fill_reports(0).expect("fills");
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!(fills[0].timestamp, OPENED_MS, "2026-10-26 12:00 UTC, never 0 and never seconds");
}

/// **No open time, no fill row, and the pass still runs.** A failed open-trades read leaves every row unstamped;
/// a row stamped `0` would be booked in 1970 by a confirm, and "now" would be a time the venue never stated.
#[test]
fn a_failed_open_times_read_reports_no_fill_and_fails_nothing() {
    let client = client_timing(
        "EURUSD",
        Some(Vec::new()),
        Some(vec![trade_row("t1", "EUR/USD", "B", 1000.0, 1.1)]),
        false,
    );
    assert_eq!(client.fetch_fill_reports(0).expect("the pass is not failed"), Vec::new());
    assert_eq!(client.fetch_position_status_reports().expect("positions")[0].qty, 1000.0);
}

/// The join: a trade the open-trades read does not list (it closed between the two reads) keeps no time and is
/// not reported; a time at or before 1970 (the shim's `0.0` for a time it could not read) is none either.
#[test]
fn a_trade_the_open_read_does_not_list_or_dates_to_1970_is_not_reported() {
    let trades = r#"[
        {"trade_id":"k1","order_id":"o1","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0},
        {"trade_id":"k2","order_id":"o2","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0},
        {"trade_id":"k3","order_id":"o3","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0}
    ]"#;
    let open = r#"[
        {"trade_id":"k1","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":46321.5},
        {"trade_id":"k3","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":0.0}
    ]"#;
    let body = with_open_times(trades, open).expect("both read");
    let fills = parse_fills_with(
        &body,
        "EURUSD",
        &mut crate::execution::trade_roots::TradeRoots::default(),
        &crate::execution::registry::OrderClientIdLookup::default(),
        &vike_order_sessions::test_support::table(),
    )
    .expect("parses");
    let got: Vec<(String, i64)> =
        fills.iter().map(|f| (f.trade_id.to_string(), f.timestamp)).collect();
    assert_eq!(got, [("k1".to_string(), OPENED_MS)]);
    assert_eq!(epoch_ms_of_ole(OLE_DAYS_AT_UNIX_EPOCH), None, "1970-01-01 itself is no stamp");
    assert_eq!(epoch_ms_of_ole(f64::NAN), None);
}

/// A Trades row whose OPEN order the exec thread still routes names our order client id: the fill the exec lane
/// missed is booked against our order on a confirm, not as a foreign fill.
#[test]
fn a_fill_row_of_an_order_we_route_names_our_order_client_id() {
    let mut ours = crate::execution::registry::OrderClientIdLookup::default();
    ours.bind(&"o-ours".into(), &"E000001".into());
    let body = r#"[
        {"trade_id":"c1","order_id":"o-ours","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0,"open_time":46321.5},
        {"trade_id":"c2","order_id":"o-foreign","instrument":"EUR/USD","buysell":"B","amount":1000,"open_rate":1.1,"commission":0.0,"open_time":46321.5}
    ]"#;
    let fills = parse_fills_with(
        body,
        "EURUSD",
        &mut crate::execution::trade_roots::TradeRoots::default(),
        &ours,
        &vike_order_sessions::test_support::table(),
    )
    .expect("parses");
    let named: Vec<_> = fills.iter().map(|f| f.order_client_id).collect();
    assert_eq!(named, [Some(vike_order_sessions::test_support::key("E000001")), None]);
}
