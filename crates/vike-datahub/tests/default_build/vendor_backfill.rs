//! A data VENDOR's `Backfill` (`BackfillTable::with_vendor`): it reaches the vendor's row with its market before
//! any venue refusal, its answer states no edges, a market on a venue's own history is refused typed, and the
//! client refuses locally against a server that mounts no vendor; and the trade-history export import beside them.

use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread;

use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_datahub::backfill::{BackfillTable, ExecFillImportFn, VendorFn};
use vike_datahub::serve_authed;
use vike_datahub_client::DatahubClient;
use vike_datahub_client::proto::{FEATURE_BACKFILL_VENDORS, FEATURE_IMPORT_EXEC_FILLS};
use vike_datahub_client::refusals::RefusalDatahubId;

fn serve_table(table: BackfillTable) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("addr");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    thread::spawn(move || {
        let _ = serve_authed(listener, store, Some(table), None, None, None, None);
    });
    addr
}

/// A vendor row that records what it was asked and writes three rows.
fn recording_vendor() -> (VendorFn, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let row: VendorFn = Box::new(move |ask, _should_stop| {
        let line = format!(
            "{}|{}|{}|{}-{}",
            ask.market.unwrap_or("-"),
            ask.symbol,
            ask.interval,
            ask.start,
            ask.end
        );
        seen.lock().unwrap().push(line);
        Ok(3)
    });
    (row, asked)
}

/// The vendor's row is asked with the market and a tick label the venue path would refuse as no bar step, and the
/// answer counts its rows and states no edges; the server advertises the lane.
#[test]
fn a_vendor_request_reaches_its_row_with_its_market() {
    let (row, asked) = recording_vendor();
    let addr = serve_table(BackfillTable::new(Vec::new()).with_vendor("tardis", row));
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert!(
        client.features().iter().any(|f| f == FEATURE_BACKFILL_VENDORS),
        "{:?}",
        client.features()
    );
    let done = client
        .backfill_vendor(("tardis", Some("binance-futures")), "BTCUSDT.P", "trades", 0, 86_399_999)
        .expect("the vendor's row answers");
    assert_eq!((done.rows_written, done.first_timestamp, done.last_timestamp), (3, None, None));
    assert_eq!(*asked.lock().unwrap(), ["binance-futures|BTCUSDT.P|trades|0-86399999"]);
}

/// A market on a venue's own history is refused, typed, naming the vendors that fetch one; nothing is run.
#[test]
fn a_market_on_a_venues_own_history_is_refused() {
    let (row, asked) = recording_vendor();
    let addr = serve_table(BackfillTable::new(Vec::new()).with_vendor("yahoo", row));
    let mut client = DatahubClient::connect(addr).expect("handshake");
    let refused = client
        .backfill_vendor(("binance", Some("binance")), "BTCUSDT", "1h", 0, 1)
        .expect_err("a venue's market is the venue");
    assert!(refused.contains(RefusalDatahubId::BackfillMarketOfAVenue.word()), "{refused}");
    assert!(refused.contains("yahoo"), "it names the vendors: {refused}");
    assert!(asked.lock().unwrap().is_empty(), "no row ran");
}

/// A server that mounts no vendor does not advertise the lane, and the client refuses locally, sending nothing.
#[test]
fn a_server_without_vendors_is_refused_before_anything_is_sent() {
    let addr = serve_table(BackfillTable::new(Vec::new()));
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert!(!client.features().iter().any(|f| f == FEATURE_BACKFILL_VENDORS));
    let refused = client
        .backfill_vendor(("tardis", Some("binance")), "BTCUSDT", "trades", 0, 1)
        .expect_err("no vendor lane");
    assert!(refused.contains(RefusalDatahubId::BackfillVendorsUnserved.word()), "{refused}");
}

/// A trade-history export's import (`BackfillTable::with_exec_fill_import`): advertised only when mounted, it reaches
/// the import with the venue, the symbol and the export's text, and answers the fill window as its edges; without it
/// the client refuses locally, and an export over one request's cap is refused before anything is sent.
#[test]
fn a_trade_history_export_reaches_the_import_and_is_refused_where_it_cannot_go() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let import: ExecFillImportFn = Box::new(move |venue, symbol, export| {
        seen.lock().unwrap().push(format!("{venue}|{symbol}|{export}"));
        Ok((2, Some(10), Some(20)))
    });
    let addr = serve_table(BackfillTable::new(Vec::new()).with_exec_fill_import(import));
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert!(
        client.features().iter().any(|f| f == FEATURE_IMPORT_EXEC_FILLS),
        "{:?}",
        client.features()
    );
    let done = client.import_exec_fills("binance", "BTCUSDT", "[]").expect("the import answers");
    assert_eq!(
        (done.rows_written, done.first_timestamp, done.last_timestamp),
        (2, Some(10), Some(20))
    );
    assert_eq!(*asked.lock().unwrap(), ["binance|BTCUSDT|[]"]);
    let huge = "x".repeat(vike_datahub_client::upload::UPLOAD_CHUNK_BYTES + 1);
    let refused = client.import_exec_fills("binance", "BTCUSDT", &huge).expect_err("over the cap");
    assert!(refused.contains(RefusalDatahubId::ImportExecFillsTooLarge.word()), "{refused}");
    assert_eq!(asked.lock().unwrap().len(), 1, "nothing more reached the import");

    let addr = serve_table(BackfillTable::new(Vec::new()));
    let mut client = DatahubClient::connect(addr).expect("handshake");
    assert!(!client.features().iter().any(|f| f == FEATURE_IMPORT_EXEC_FILLS));
    let refused = client.import_exec_fills("binance", "BTCUSDT", "[]").expect_err("no import");
    assert!(refused.contains(RefusalDatahubId::ImportExecFillsUnserved.word()), "{refused}");
}
