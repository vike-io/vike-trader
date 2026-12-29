//! The OANDA `ReconcileClient` reads every symbol the engine admitted on demand (decision 0173), beside the
//! mounted one - over a SCRIPTED LOOPBACK HTTP double, never the venue: the real `ReconcileClientOanda` dials
//! `127.0.0.1` and the double answers by the request line.
//!
//! What this pins: a pass with nothing admitted makes the request it always made; an admitted symbol is
//! read with the same request shape (one order read per instrument), its fills and position come out of
//! the account-wide bodies, two spellings of one user name are read once, the client claims only what it
//! reads, and ONE failed read fails the whole fetch (the restore planner reads an order a successful
//! report lacks as gone), as does a name with no kept row (decision 0290). The binary's kept list is held by
//! [`config`].
//!
//! The last tests use the SAME double for the fill floor between two runs of the node
//! (`crates/bridges/oanda/src/reconcile/fill_floor.rs`): a fill that happened while the node was down is read by the
//! first pass after the restart and names its order, a first start begins where it always did and leaves a
//! floor behind, and a floor that cannot be trusted is not used.
//!
//! The next section scripts OANDA's passing `401 Insufficient authorization` (`reconcile/mod.rs`'s module doc): a
//! read asks again, a 401 that lasts fails the fetch the same way each pass, and a pass that fails after its fill
//! read gives up neither the floor nor the fills. The last one scripts a connect probe that can pass later: the
//! client is built, the next pass probes, and a refusal ends it.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::json;
use vike_execution::recon::ReconcileClient;
use vike_oanda::refusals::RefusalOandaReconcile;
use vike_oanda::{OandaConfig, ReconcileClientOanda};
use vike_order_sessions::test_support::{key, table};

/// `(a text the request line contains, status, body)`; the first route that matches answers, and a route
/// that has a LATER twin (the same text) is used up by that answer, so one request line can be scripted
/// to answer differently the second time.
type Route = (&'static str, u16, String);

/// A loopback HTTP double answering up to `expect` requests. It listens from before its address is handed out until
/// the `expect`-th request or [`Double::join`], never until a clock runs out: a ten-second life once refused a slow
/// test's last connect on a loaded CI box. Each request is read to its blank line or the client's close, with no timer.
fn serve(mut routes: Vec<Route>, expect: usize) -> (SocketAddr, Double) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let done = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&done);
    let handle = thread::spawn(move || {
        let mut served = Vec::new();
        while served.len() < expect {
            let (mut sock, _) = listener.accept().expect("accept a loopback connection");
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let mut buffer = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..n]);
            }
            let line =
                String::from_utf8_lossy(&buffer).lines().next().unwrap_or_default().to_string();
            let at = routes.iter().position(|(key, _, _)| line.contains(key));
            let (status, body) = at.map_or((404, "{}".to_string()), |i| {
                let (key, status, body) = routes[i].clone();
                if routes[i + 1..].iter().any(|(later, _, _)| *later == key) {
                    routes.remove(i);
                }
                (status, body)
            });
            served.push(line);
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(reply.as_bytes());
            let _ = sock.flush();
        }
        served
    });
    (addr, Double { addr, done, thread: handle })
}

/// The double's thread, until the test says it made its last request.
struct Double {
    addr: SocketAddr,
    done: Arc<AtomicBool>,
    thread: thread::JoinHandle<Vec<String>>,
}

impl Double {
    /// Every request line the double served, in order.
    fn join(self) -> thread::Result<Vec<String>> {
        self.done.store(true, Ordering::SeqCst);
        // Wakes the accept; refused, and so ignored, when the double already stopped at its `expect`-th request.
        let _ = TcpStream::connect(self.addr);
        self.thread.join()
    }
}

/// The client's config over the double; the binary's kept list is held first, so the user name `EURUSD` reads the
/// wire `EUR_USD` (decision 0290).
fn config(addr: SocketAddr) -> OandaConfig {
    crate::kept_list_for_tests();
    OandaConfig {
        api_token: vike_model::secret::Secret::new("tok".to_string()),
        account_id: "acct-1".to_string(),
        rest_base: format!("http://{addr}"),
        stream_base: format!("http://{addr}"),
    }
}

fn summary() -> Route {
    (
        "/summary",
        200,
        json!({ "account": { "currency": "USD", "lastTransactionID": "100" } }).to_string(),
    )
}

fn order(id: &str, instrument: &str, order_client_id: &str) -> serde_json::Value {
    json!({
        "id": id, "createTime": "1.0", "type": "LIMIT", "instrument": instrument,
        "units": "100", "state": "PENDING", "clientExtensions": { "id": order_client_id }
    })
}

/// With nothing admitted a pass makes exactly the request it always made, and the client claims an EMPTY
/// list (a claim: "told nothing").
#[test]
fn nothing_admitted_reads_the_mounted_instrument_with_the_old_request() {
    let orders = json!({ "orders": [order("11", "EUR_USD", "c-eur")] }).to_string();
    let (addr, served) = serve(vec![("/orders?", 200, orders), summary()], 2);
    let client =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", None, table()).expect("connect");
    assert_eq!(client.admitted_symbols(), Some(vec![]));
    let reports = client.fetch_order_status_reports(0).expect("orders");
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].symbol, "EURUSD");
    let lines = served.join().expect("double");
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[1]
            .contains("GET /v3/accounts/acct-1/orders?instrument=EUR_USD&state=PENDING&count=500"),
        "{}",
        lines[1]
    );
}

/// An admitted symbol's resting orders are read with the SAME request shape, once per instrument; a
/// second spelling of one user name adds no read and the mounted symbol told again adds none either.
#[test]
fn an_admitted_symbol_has_its_orders_read_once_per_instrument() {
    let eur = json!({ "orders": [order("11", "EUR_USD", "c-eur")] }).to_string();
    let gbp = json!({ "orders": [order("12", "GBP_USD", "c-gbp")] }).to_string();
    let (addr, served) = serve(
        vec![("instrument=EUR_USD", 200, eur), ("instrument=GBP_USD", 200, gbp), summary()],
        3,
    );
    let client =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", None, table()).expect("connect");
    for told in ["gbpusd", "GBPUSD", "EURUSD", "eurusd"] {
        client.admit_symbol(told);
    }
    assert_eq!(
        client.admitted_symbols(),
        Some(vec!["GBPUSD".to_string()]),
        "the list is what it was told (the mounted symbol excluded), upper-cased"
    );
    let reports = client.fetch_order_status_reports(0).expect("orders");
    let seen: Vec<(&str, &str)> =
        reports.iter().map(|r| (r.symbol.as_str(), r.venue_order_id.as_str())).collect();
    assert_eq!(
        seen,
        [("EURUSD", "11"), ("GBPUSD", "12")],
        "mounted first, under the told spelling"
    );
    let lines = served.join().expect("double");
    assert_eq!(lines.len(), 3, "connect plus ONE read per instrument: {lines:?}");
}

/// **A symbol with no kept row fails the whole fetch in words and reads nothing** (decision 0290): the old wire
/// spelling `GBP_USD` names no row, and a report that left the instrument out would read its orders as gone.
#[test]
fn an_admitted_name_with_no_kept_row_fails_the_fetch_and_reads_nothing() {
    let (addr, served) = serve(vec![summary()], 1);
    let client =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", None, table()).expect("connect");
    client.admit_symbol("GBP_USD");
    for why in [
        client.fetch_order_status_reports(0).expect_err("no row for GBP_USD"),
        client.fetch_fill_reports(0).expect_err("no row for GBP_USD"),
    ] {
        assert!(why.contains("GBP_USD") && why.contains("kept list"), "{why}");
    }
    assert_eq!(served.join().expect("double").len(), 1, "the connect, and no report read");
}

/// Positions and fills are account-wide on the wire: one body each, parsed per instrument. An admitted
/// instrument the account never traded is a FLAT row (so a stale local position is still detectable), and
/// a fill of an instrument nobody admitted is not reported.
#[test]
fn positions_and_fills_come_out_of_one_account_wide_body_each() {
    let positions = json!({ "positions": [
        { "instrument": "GBP_USD", "long": { "units": "1000", "averagePrice": "1.25000" },
          "short": { "units": "0" } },
        { "instrument": "USD_JPY", "long": { "units": "5", "averagePrice": "150.000" },
          "short": { "units": "0" } },
    ] })
    .to_string();
    let fills = json!({
        "transactions": [
            { "id": "101", "type": "ORDER_FILL", "instrument": "GBP_USD", "units": "1000",
              "price": "1.25000", "orderID": "9", "time": "2.0", "clientExtensions": { "id": "c-gbp" } },
            { "id": "102", "type": "ORDER_FILL", "instrument": "EUR_USD", "units": "-50",
              "price": "1.10000", "orderID": "10", "time": "3.0" },
            { "id": "103", "type": "ORDER_FILL", "instrument": "USD_JPY", "units": "5",
              "price": "150.000", "orderID": "11", "time": "4.0" },
        ],
        "lastTransactionID": "103"
    })
    .to_string();
    let (addr, served) = serve(
        vec![("/positions", 200, positions), ("/transactions/sinceid", 200, fills), summary()],
        3,
    );
    let client =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", None, table()).expect("connect");
    client.admit_symbol("GBPUSD");

    let held = client.fetch_position_status_reports().expect("positions");
    let held: Vec<(&str, f64)> = held.iter().map(|p| (p.symbol.as_str(), p.qty)).collect();
    assert_eq!(
        held,
        [("EURUSD", 0.0), ("GBPUSD", 1000.0)],
        "mounted flat row, then the admitted one"
    );

    let filled = client.fetch_fill_reports(0).expect("fills");
    let filled: Vec<(&str, String, f64)> =
        filled.iter().map(|f| (f.symbol.as_str(), f.trade_id.to_string(), f.last_qty)).collect();
    assert_eq!(
        filled,
        [("EURUSD", "102".to_string(), 50.0), ("GBPUSD", "101".to_string(), 1000.0)],
        "an unadmitted instrument's fill (USD_JPY) is not reported"
    );
    assert_eq!(
        served.join().expect("double").len(),
        3,
        "connect, ONE positions read, ONE fills read"
    );
}

/// An `ORDER_FILL` transaction body for `sinceid` (`last` is the account's `lastTransactionID`).
fn fills_body(rows: &[(&str, &str, &str)], last: &str) -> String {
    let transactions: Vec<_> = rows
        .iter()
        .map(|(id, instrument, units)| {
            json!({ "id": id, "type": "ORDER_FILL", "instrument": instrument, "units": units,
                    "price": "1.25000", "orderID": "9", "time": "2.0" })
        })
        .collect();
    json!({ "transactions": transactions, "lastTransactionID": last }).to_string()
}

/// Each fill as `<symbol> <trade id>`.
fn trade_ids(reports: &[vike_model::FillReport]) -> Vec<String> {
    reports.iter().map(|f| format!("{} {}", f.symbol, f.trade_id)).collect()
}

/// The fills of one pass as the node asks it (`ReconcileClient::fetch_mass_status`'s order): the orders, whose read moves
/// the floor past the last pass that answered, the fills, then the positions read that makes this pass one.
fn fills_of_a_pass(client: &ReconcileClientOanda) -> Result<Vec<vike_model::FillReport>, String> {
    client.fetch_mass_status(0).map(|pass| pass.fills).map_err(|e| e.text)
}

fn no_positions() -> Route {
    ("/positions", 200, json!({ "positions": [] }).to_string())
}

fn no_orders() -> Route {
    ("/orders?", 200, json!({ "orders": [] }).to_string())
}

/// **A pass that ran before the admission reached the client does not lose that symbol's fills** (the
/// floor is account-wide: pass 1 advanced it over a GBP_USD fill nobody read). The admitted instrument is
/// read ONCE from the floor the client started with, the others are not re-reported, and the pass after
/// that is the plain one-read pass again.
#[test]
fn a_symbol_admitted_after_the_floor_moved_gets_the_fills_the_floor_passed() {
    let first = fills_body(&[("101", "GBP_USD", "1000"), ("102", "EUR_USD", "-50")], "103");
    let second = fills_body(&[("104", "EUR_USD", "10")], "104");
    let (addr, served) = serve(
        vec![
            ("sinceid?id=100&", 200, first),
            ("sinceid?id=103&", 200, second),
            ("sinceid?id=104&", 200, fills_body(&[], "104")),
            no_positions(),
            no_orders(),
            summary(),
        ],
        13,
    );
    let client =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", None, table()).expect("connect");

    let one = fills_of_a_pass(&client).expect("pass 1: the mounted instrument only");
    assert_eq!(trade_ids(&one), ["EURUSD 102"], "GBP_USD is not read yet");

    client.admit_symbol("GBPUSD");
    let two = fills_of_a_pass(&client).expect("pass 2");
    assert_eq!(
        trade_ids(&two),
        ["EURUSD 104", "GBPUSD 101"],
        "the new fill, and the admitted one's older fill; 102 is not reported twice"
    );

    let three = fills_of_a_pass(&client).expect("pass 3");
    assert!(three.is_empty(), "{three:?}: the backfill happens once");
    let lines = served.join().expect("double");
    let reads: Vec<_> = lines.iter().filter(|l| l.contains("sinceid")).collect();
    assert_eq!(reads.len(), 4, "pass 1, pass 2 (plus ONE backfill read), pass 3: {lines:?}");
    assert!(reads[2].contains("sinceid?id=100&type=ORDER_FILL"), "{}", reads[2]);
    assert!(reads[3].contains("sinceid?id=104&"), "{}", reads[3]);
}

/// A failed backfill fails the fetch BEFORE the floor moves: the next pass asks again from the same floor
/// and still reports the admitted symbol's fill (and the mounted one's, which the failed pass did not lose).
#[test]
fn a_failed_backfill_leaves_the_floor_where_it_was() {
    let old = fills_body(&[("101", "GBP_USD", "1000")], "103");
    let new = fills_body(&[("105", "EUR_USD", "10")], "105");
    let (addr, served) = serve(
        vec![
            ("sinceid?id=100&", 200, fills_body(&[], "103")),
            ("sinceid?id=100&", 500, json!({ "errorMessage": "boom" }).to_string()),
            ("sinceid?id=100&", 200, old),
            ("sinceid?id=103&", 200, new),
            no_positions(),
            no_orders(),
            summary(),
        ],
        13,
    );
    let client =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", None, table()).expect("connect");
    assert!(fills_of_a_pass(&client).expect("pass 1").is_empty());
    client.admit_symbol("GBPUSD");

    let why = fills_of_a_pass(&client).expect_err("the backfill read failed");
    assert!(why.contains("500") || why.contains("boom"), "{why}");
    let again = fills_of_a_pass(&client).expect("pass 3: same floor, backfill answers");
    assert_eq!(trade_ids(&again), ["EURUSD 105", "GBPUSD 101"]);
    let lines = served.join().expect("double");
    let from_103 = lines.iter().filter(|l| l.contains("sinceid?id=103&")).count();
    assert_eq!(from_103, 2, "the failed pass did not advance the floor: {lines:?}");
}

/// One failed read fails the WHOLE fetch: a report that lacks an admitted symbol's orders because its
/// read failed would let the restore planner retire them as gone.
#[test]
fn one_failed_instrument_read_fails_the_whole_order_fetch() {
    let eur = json!({ "orders": [order("11", "EUR_USD", "c-eur")] }).to_string();
    let (addr, served) = serve(
        vec![
            ("instrument=EUR_USD", 200, eur),
            ("instrument=GBP_USD", 500, json!({ "errorMessage": "boom" }).to_string()),
            summary(),
        ],
        3,
    );
    let client =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", None, table()).expect("connect");
    client.admit_symbol("GBPUSD");
    let why = client.fetch_order_status_reports(0).expect_err("the second read failed");
    assert!(why.contains("500") || why.contains("boom"), "{why}");
    assert_eq!(served.join().expect("double").len(), 3);
}

// --- the fill floor between two runs of the node (`crate::fill_floor`) ---------------------------------

/// A `/summary` body whose `lastTransactionID` is `last`.
fn summary_at(last: &str) -> Route {
    (
        "/summary",
        200,
        json!({ "account": { "currency": "USD", "lastTransactionID": last } }).to_string(),
    )
}

/// The one floor file a state directory holds, if any (one account, one file), and the floor it states.
fn floor_on_disk(dir: &std::path::Path) -> Option<u64> {
    let mut files = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("oanda-fill-floor-"));
    let file = files.next()?;
    assert!(files.next().is_none(), "one account, one file");
    let text = std::fs::read_to_string(file.path()).ok()?;
    serde_json::from_str::<serde_json::Value>(&text).ok()?.get("floor")?.as_u64()
}

/// Overwrite the floor the last run left, as an operator's disk or an older run might have.
fn plant_floor(dir: &std::path::Path, floor: u64) {
    let file = std::fs::read_dir(dir)
        .expect("the state directory")
        .filter_map(Result::ok)
        .find(|e| e.file_name().to_string_lossy().starts_with("oanda-fill-floor-"))
        .expect("a floor file to overwrite");
    std::fs::write(file.path(), json!({ "floor": floor }).to_string()).expect("plant the floor");
}

fn state_dir() -> vike_paths::scratch::ScratchDir {
    vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "oanda-floor-offline")
        .expect("a scratch state directory")
}

/// **The measured defect (2026-10-26, v0.1.90): a stop fired while the node was down and the first pass after
/// the start found no row that named the order.** Two runs of one account over one double. Run 1 connects at
/// transaction 100, reads a quiet pass and stops. The stop fills as transaction 104 while the node is down.
/// Run 2 connects when the account is at 105: its floor is the one run 1 left, so its first pass reads from
/// 100, finds the fill (the top-level `clientOrderID` the venue stamps on it) and names the order, and when the next
/// pass asks the floor moves to 105 for the run after.
#[test]
fn a_fill_made_while_the_node_was_down_is_read_by_the_first_pass_after_the_restart() {
    let dir = state_dir();
    let down_time_fill = json!({
        "transactions": [{ "id": "104", "type": "ORDER_FILL", "instrument": "EUR_USD", "units": "-1",
            "price": "1.12151", "orderID": "83", "time": "2.0", "clientOrderID": "b7oandass" }],
        "lastTransactionID": "105"
    })
    .to_string();
    let (addr, served) = serve(
        vec![
            summary_at("100"),
            summary_at("105"),
            ("sinceid?id=100&", 200, fills_body(&[], "100")),
            ("sinceid?id=100&", 200, down_time_fill),
            no_positions(),
            no_orders(),
        ],
        9,
    );

    let run_one =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table()).expect("run 1");
    assert_eq!(floor_on_disk(&dir), Some(100), "a floor is left the moment a first start connects");
    assert!(fills_of_a_pass(&run_one).expect("a quiet pass").is_empty());
    assert_eq!(floor_on_disk(&dir), Some(100), "nothing moved, nothing to write");
    drop(run_one);

    let run_two =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table()).expect("run 2");
    assert_eq!(floor_on_disk(&dir), Some(100), "run 1's floor is kept, not replaced by the latest");
    let fills = fills_of_a_pass(&run_two).expect("the first pass after the restart");
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!(fills[0].trade_id, "104");
    assert_eq!(fills[0].symbol, "EURUSD");
    assert_eq!(fills[0].order_client_id, Some(key("b7oandass")), "the fill names our order");
    assert_eq!(floor_on_disk(&dir), Some(100), "the node has not asked for its next pass yet");
    run_two.fetch_order_status_reports(0).expect("the next pass");
    assert_eq!(floor_on_disk(&dir), Some(105), "it did: the next run starts there");

    let lines = served.join().expect("double");
    assert!(lines[6].contains("sinceid?id=100&type=ORDER_FILL"), "{}", lines[6]);
}

/// **A node that stops before it has folded a pass loses nothing to the floor.** The positions read answers and the
/// process stops before the node asks for another pass: the floor on disk has not moved, so the next run reads the
/// same fill again and names it (`engine_fill.rs`'s `a_fill_read_again_after_a_restart_is_no_divergence` is why a fill
/// the engine did fold costs nothing). Only the next pass's orders read moves it, and a pass that then fails keeps
/// what the pass before it reported.
#[test]
fn the_floor_moves_at_the_next_passs_orders_read_not_at_the_positions_answer() {
    let dir = state_dir();
    let (addr, served) = serve(
        vec![
            summary_at("100"),
            summary_at("105"),
            no_orders(),
            no_orders(),
            ("/orders?", 500, json!({ "errorMessage": "boom" }).to_string()),
            no_orders(),
            ("sinceid?id=100&", 200, fills_body(&[("104", "EUR_USD", "-1")], "105")),
            ("sinceid?id=105&", 200, fills_body(&[], "105")),
            no_positions(),
        ],
        12,
    );

    let run_one =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table()).expect("run 1");
    assert_eq!(trade_ids(&fills_of_a_pass(&run_one).expect("a pass")), ["EURUSD 104"]);
    assert_eq!(floor_on_disk(&dir), Some(100), "answered, not yet the node's");
    drop(run_one);

    let run_two =
        ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table()).expect("run 2");
    let again = fills_of_a_pass(&run_two).expect("the first pass after the restart");
    assert_eq!(trade_ids(&again), ["EURUSD 104"], "read again, from the same floor");
    assert_eq!(floor_on_disk(&dir), Some(100));

    run_two.fetch_order_status_reports(0).expect_err("the next pass's orders read fails");
    assert_eq!(floor_on_disk(&dir), Some(105), "the node asked: the last pass is its own");
    assert!(fills_of_a_pass(&run_two).expect("a quiet pass").is_empty());
    let lines = served.join().expect("double");
    assert_eq!(lines.iter().filter(|l| l.contains("sinceid?id=100&")).count(), 2, "{lines:?}");
    assert_eq!(lines.iter().filter(|l| l.contains("sinceid?id=105&")).count(), 1, "{lines:?}");
}

/// **A link flap or a restart of the tradehub alone loses nothing to the floor.** A session outlives its lease, so the
/// SAME client takes the new lease's first pass, and the old connection's reply may never have been folded. Told the
/// lease ended, the client moves no floor at that pass's orders read and names the fill again; the pass after it, on a
/// lease that stayed, moves the floor as ever. On the old code that first orders read moved the floor to 105 and the
/// fill was named by no later pass, leaving a `PositionDrift`.
#[test]
fn a_new_lease_reads_again_the_fills_the_last_one_was_answered_and_moves_no_floor() {
    let dir = state_dir();
    let (addr, served) = serve(
        vec![
            summary_at("100"),
            no_orders(),
            ("sinceid?id=100&", 200, fills_body(&[("104", "EUR_USD", "-1")], "105")),
            ("sinceid?id=105&", 200, fills_body(&[], "105")),
            no_positions(),
        ],
        10,
    );
    let client = ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table())
        .expect("connect");
    let old_lease = fills_of_a_pass(&client).expect("answered on the lease that then ended");
    assert_eq!(trade_ids(&old_lease), ["EURUSD 104"]);

    client.lease_ended();
    let new_lease = fills_of_a_pass(&client).expect("the new lease's first pass");
    assert_eq!(trade_ids(&new_lease), ["EURUSD 104"], "named again, from the same floor");
    assert_eq!(floor_on_disk(&dir), Some(100), "the new lease's orders read moved nothing");

    assert!(fills_of_a_pass(&client).expect("the next pass").is_empty());
    assert_eq!(floor_on_disk(&dir), Some(105), "that lease stayed, so its last pass is the node's");
    let lines = served.join().expect("double");
    let from = |id: &str| lines.iter().filter(|l| l.contains(id)).count();
    assert_eq!((from("sinceid?id=100&"), from("sinceid?id=105&")), (2, 1), "{lines:?}");
}

/// What the old lease read and never had answered dies with it too: a positions read on the new lease is no answer
/// to a fill read of the old one, so the orders read after it moves no floor.
#[test]
fn a_fill_read_of_an_ended_lease_is_not_answered_by_the_next_lease() {
    let dir = state_dir();
    let (addr, served) = serve(
        vec![
            summary_at("100"),
            no_orders(),
            ("sinceid?id=100&", 200, fills_body(&[("104", "EUR_USD", "-1")], "105")),
            no_positions(),
        ],
        6,
    );
    let client = ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table())
        .expect("connect");
    client.fetch_order_status_reports(0).expect("orders");
    client.fetch_fill_reports(0).expect("fills, and the lease ends before its positions read");

    client.lease_ended();
    client.fetch_position_status_reports().expect("positions on the new lease");
    client.fetch_order_status_reports(0).expect("orders on the new lease");
    assert_eq!(floor_on_disk(&dir), Some(100), "nothing the old lease read moved the floor");
    assert_eq!(trade_ids(&client.fetch_fill_reports(0).expect("fills")), ["EURUSD 104"]);
    served.join().expect("double");
}

/// Without a state directory (a test, a tool) and on a first start the client begins where it always did:
/// at the account's latest transaction.
#[test]
fn a_start_with_nothing_persisted_begins_at_the_latest_transaction() {
    let dir = state_dir();
    let (addr, served) = serve(
        vec![
            summary_at("100"),
            summary_at("100"),
            ("sinceid?id=100&", 200, fills_body(&[], "100")),
            ("sinceid?id=100&", 200, fills_body(&[], "100")),
        ],
        4,
    );
    for state in [None, Some(&*dir)] {
        let client = ReconcileClientOanda::connect(&config(addr), "EURUSD", state, table())
            .expect("connect");
        assert!(client.fetch_fill_reports(0).expect("pass").is_empty());
    }
    served.join().expect("double");
    assert_eq!(
        floor_on_disk(&dir),
        Some(100),
        "only the start that was handed a directory keeps a floor"
    );
}

/// A floor that cannot be trusted is not used, and is replaced: one ABOVE the account's latest transaction (an
/// account that was reset) and one so far behind that the gap cannot be read in one request.
#[test]
fn a_floor_above_the_latest_or_too_far_behind_it_starts_at_the_latest_and_is_replaced() {
    let dir = state_dir();
    let (addr, served) = serve(
        vec![
            summary_at("1000"),
            summary_at("1000"),
            summary_at("1000"),
            ("sinceid?id=1000&", 200, fills_body(&[], "1000")),
            ("sinceid?id=1000&", 200, fills_body(&[], "1000")),
        ],
        5,
    );
    // The first connect leaves the file the others overwrite.
    ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table())
        .expect("first start");
    for (planted, why) in [(2_000, "above the latest"), (10, "far behind the latest")] {
        plant_floor(&dir, planted);
        let client = ReconcileClientOanda::connect(&config(addr), "EURUSD", Some(&dir), table())
            .expect("connect");
        assert_eq!(floor_on_disk(&dir), Some(1000), "{why}: replaced by the latest");
        assert!(client.fetch_fill_reports(0).expect("pass").is_empty(), "{why}");
    }
    let lines = served.join().expect("double");
    assert!(
        lines.iter().filter(|l| l.contains("sinceid?id=1000&")).count() == 2,
        "both passes read from the latest, never from the untrusted floor: {lines:?}"
    );
}

// --- OANDA's passing 401 (`reconcile/mod.rs`'s module doc) -------------------------------------------------

fn refused() -> String {
    json!({ "errorMessage": "Insufficient authorization to perform request." }).to_string()
}

/// A client that asks again at once; the waits themselves are constants.
fn asks_again_at_once(addr: SocketAddr, state: Option<&std::path::Path>) -> ReconcileClientOanda {
    ReconcileClientOanda::connect_pausing(
        &config(addr),
        "EURUSD",
        state,
        [Duration::ZERO; 2],
        table(),
    )
    .expect("connect")
}

/// **The measured flap (the CI box, 2026-10-16 to 2026-11-06): one 401 cost a whole pass, a WARN and a `reconcile leg
/// resumed`.** One refusal on EACH read of a pass, and on the connect probe that would leave the session with no
/// reconcile at all: every read answers, the pass reports all of it, and each read asked exactly twice.
#[test]
fn a_401_the_next_ask_does_not_repeat_fails_no_read() {
    let balance =
        json!({ "account": { "currency": "USD", "lastTransactionID": "100", "balance": "12.5" } })
            .to_string();
    let orders = json!({ "orders": [order("11", "EUR_USD", "c-eur")] }).to_string();
    let positions = json!({ "positions": [
        { "instrument": "EUR_USD", "long": { "units": "1000", "averagePrice": "1.10000" },
          "short": { "units": "0" } },
    ] })
    .to_string();
    let (addr, served) = serve(
        vec![
            ("/summary", 401, refused()),
            ("/summary", 200, balance.clone()),
            ("/summary", 401, refused()),
            ("/summary", 200, balance),
            ("/orders?", 401, refused()),
            ("/orders?", 200, orders),
            ("sinceid?", 401, refused()),
            ("sinceid?", 200, fills_body(&[("101", "EUR_USD", "1000")], "101")),
            ("/positions", 401, refused()),
            ("/positions", 200, positions),
        ],
        10,
    );
    let client = asks_again_at_once(addr, None);
    let pass = client.fetch_mass_status(0).expect("no read of the pass fails");
    assert_eq!(pass.orders.len(), 1);
    assert_eq!(trade_ids(&pass.fills), ["EURUSD 101"]);
    assert_eq!(pass.positions[0].qty, 1000.0);
    assert_eq!(client.fetch_balance(), Ok(Some(12.5)));
    assert_eq!(served.join().expect("double").len(), 10, "five reads, each asked twice");
}

/// A 401 that lasts fails the fetch after three asks, asks nothing further of the pass, and reads the same on
/// every pass, so the manager's edge on the reason says it ONCE. The text says what the owner would check.
#[test]
fn a_401_that_lasts_fails_the_pass_once_in_the_same_words() {
    let (addr, served) = serve(vec![summary(), ("/orders?", 401, refused())], 7);
    let client = asks_again_at_once(addr, None);
    let first = client.fetch_mass_status(0).expect_err("the venue refuses").text;
    let second = client.fetch_mass_status(0).expect_err("the venue still refuses").text;
    assert_eq!(first, second, "a text that changes per pass would WARN per pass");
    assert!(
        first
            .starts_with("orders: OANDA error 401: Insufficient authorization to perform request."),
        "{first}"
    );
    assert!(first.contains("Asked 3 times") && first.contains("API_KEY"), "{first}");
    let lines = served.join().expect("double");
    assert_eq!(lines.len(), 7, "connect, then three asks a pass: {lines:?}");
    assert!(lines[1..].iter().all(|l| l.contains("/orders?")), "the pass stops there: {lines:?}");
}

/// **A pass that fails on its positions read eats no fill.** The node drops the whole pass, so the fill it read
/// reached no engine: the floor, on disk too, stays where it was and the next pass names the fill. On the old
/// code the floor had moved with the fill read, and the fill was left to show as a `PositionDrift`.
#[test]
fn a_pass_that_fails_after_its_fill_read_keeps_the_floor_and_the_fill() {
    let dir = state_dir();
    let fill = json!({
        "transactions": [{ "id": "104", "type": "ORDER_FILL", "instrument": "EUR_USD", "units": "-1",
            "price": "1.12151", "orderID": "83", "time": "2.0", "clientOrderID": "b7oandass" }],
        "lastTransactionID": "105"
    })
    .to_string();
    let (addr, served) = serve(
        vec![
            summary_at("100"),
            ("/orders?", 200, json!({ "orders": [] }).to_string()),
            ("sinceid?id=100&", 200, fill),
            ("sinceid?id=105&", 200, fills_body(&[], "105")),
            ("/positions", 401, refused()),
            ("/positions", 401, refused()),
            ("/positions", 401, refused()),
            no_positions(),
        ],
        12,
    );
    let client = asks_again_at_once(addr, Some(&dir));

    let why = client.fetch_mass_status(0).expect_err("the positions read is refused").text;
    assert!(why.starts_with("positions: OANDA error 401"), "{why}");
    assert_eq!(
        floor_on_disk(&dir),
        Some(100),
        "nothing was reported, so the next run reads it too"
    );

    let pass = client.fetch_mass_status(0).expect("the venue answers again");
    assert_eq!(trade_ids(&pass.fills), ["EURUSD 104"], "the failed pass's fill is reported");
    assert_eq!(pass.fills[0].order_client_id, Some(key("b7oandass")));
    assert_eq!(floor_on_disk(&dir), Some(100), "reported, and the node has not asked again yet");

    assert!(client.fetch_mass_status(0).expect("a quiet pass").fills.is_empty());
    assert_eq!(floor_on_disk(&dir), Some(105), "the next pass asked, so the floor moved");
    let lines = served.join().expect("double");
    let from = |id: &str| lines.iter().filter(|l| l.contains(id)).count();
    assert_eq!((from("sinceid?id=100&"), from("sinceid?id=105&")), (2, 1), "{lines:?}");
}

/// **A 200 with no array is not an empty report.** An empty read of a real book is what a false "gone" and a false
/// drift are made of, and an empty fill read would move the floor past fills nobody saw. Each read's body comes back
/// without its array: the pass fails naming the read, and the floor stays.
#[test]
fn a_200_without_its_array_fails_the_pass_and_keeps_the_floor() {
    let empty = json!({ "lastTransactionID": "105" }).to_string();
    let reads = [("orders", "orders"), ("fills", "transactions"), ("positions", "positions")];
    for ((read, key), expect) in reads.into_iter().zip([2, 3, 4]) {
        let dir = state_dir();
        let body = |of: &str, good: serde_json::Value| {
            if of == read { empty.clone() } else { good.to_string() }
        };
        let (addr, served) = serve(
            vec![
                summary_at("100"),
                ("/orders?", 200, body("orders", json!({ "orders": [] }))),
                (
                    "sinceid?",
                    200,
                    body("fills", json!({ "transactions": [], "lastTransactionID": "105" })),
                ),
                ("/positions", 200, body("positions", json!({ "positions": [] }))),
            ],
            expect,
        );
        let client = asks_again_at_once(addr, Some(&dir));
        let why = client.fetch_mass_status(0).expect_err(read).text;
        assert_eq!(why, RefusalOandaReconcile::NoArray { what: read, key }.to_string(), "{read}");
        assert_eq!(floor_on_disk(&dir), Some(100), "{read}: no fill read may move the floor");
        assert_eq!(served.join().expect("double").len(), expect, "{read}");
    }
}

/// The same for the backfill of a newly admitted instrument: the failed pass read its fills and reported
/// nothing, so the next pass reads them from the start floor again instead of counting them as read.
#[test]
fn a_backfill_read_by_a_failed_pass_is_read_again() {
    let (addr, served) = serve(
        vec![
            summary(),
            ("sinceid?id=100&", 200, fills_body(&[("101", "GBP_USD", "1000")], "103")),
            ("sinceid?id=103&", 200, fills_body(&[], "103")),
            no_positions(),
            ("/positions", 401, refused()),
            ("/positions", 401, refused()),
            ("/positions", 401, refused()),
            no_positions(),
            no_orders(),
        ],
        16,
    );
    let client = asks_again_at_once(addr, None);
    assert!(fills_of_a_pass(&client).expect("pass 1: GBP_USD is not read yet").is_empty());

    client.admit_symbol("GBPUSD");
    fills_of_a_pass(&client).expect_err("pass 2 is refused on its positions");
    let three = fills_of_a_pass(&client).expect("pass 3");
    assert_eq!(trade_ids(&three), ["GBPUSD 101"]);
    assert_eq!(served.join().expect("double").len(), 16);
}

// --- a connect probe that can pass later (`reconcile/mod.rs`'s `PendingProbe`) --------------------------------------

fn down() -> Route {
    ("/summary", 503, json!({ "errorMessage": "service unavailable" }).to_string())
}

/// The start's probe is answered 503: the client is still built, the next pass probes once and reads, and the probe
/// is not asked again.
#[test]
fn a_connect_probe_that_can_pass_later_is_made_by_the_next_pass() {
    let orders = json!({ "orders": [order("11", "EUR_USD", "c-eur")] }).to_string();
    let (addr, served) = serve(vec![down(), summary(), ("/orders?", 200, orders)], 4);
    let client = asks_again_at_once(addr, None);
    let reports = client.fetch_order_status_reports(0).expect("the pass probes, then reads");
    assert_eq!(reports.len(), 1);
    client.fetch_order_status_reports(0).expect("the probe is kept");
    let served = served.join().expect("double");
    assert_eq!(served.iter().filter(|l| l.contains("/summary")).count(), 2, "{served:?}");
}

/// Nothing listens: the pass's probe fails in words, and the read right behind it waits the ladder's step instead of
/// probing again.
#[test]
fn a_pass_whose_probe_is_not_answered_fails_in_words_and_the_read_behind_it_waits() {
    // Port 1 is below every ephemeral range, so no test's listener can be handed it; a port bound and released can be.
    let addr: SocketAddr = "127.0.0.1:1".parse().expect("a loopback address");
    let client = asks_again_at_once(addr, None);
    let first = client.fetch_position_status_reports().expect_err("not reached");
    assert!(first.contains("the connect probe did not answer"), "{first}");
    let behind = client.fetch_balance().expect_err("still not probed");
    assert!(behind.text.contains("the next one is in"), "{behind}");
}

/// A refused probe leaves no client, at the start as before; a later refusal ends the probes, and every later read
/// fails in its words.
#[test]
fn a_refused_probe_ends_it_at_the_start_or_later() {
    let (addr, served) = serve(vec![("/summary", 403, refused())], 1);
    let start = ReconcileClientOanda::connect_pausing(
        &config(addr),
        "EURUSD",
        None,
        [Duration::ZERO; 2],
        table(),
    );
    assert!(start.is_err(), "a refusal at the start is no client");
    assert_eq!(served.join().expect("double").len(), 1);

    let (addr, served) = serve(vec![down(), ("/summary", 403, refused())], 2);
    let client = asks_again_at_once(addr, None);
    let refused_words = client.fetch_order_status_reports(0).expect_err("refused");
    let why = "OANDA error 403: Insufficient authorization to perform request.".to_string();
    assert_eq!(refused_words, RefusalOandaReconcile::ProbeRefused { why }.to_string());
    assert_eq!(client.fetch_order_status_reports(0).expect_err("still refused"), refused_words);
    assert_eq!(served.join().expect("double").len(), 2, "no probe after the refusal");
}
