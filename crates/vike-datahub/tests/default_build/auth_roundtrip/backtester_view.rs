//! **The research cloud's rows 9.3 to 9.5 on the wire** (decision 0288's amendment of 2026-12-11): a `backtester`
//! device reads history, the store's catalog cut to the market plane ON THE SERVER, the venues' kept lists without a row
//! the operator wrote by hand and without the operator's own lists, its own symbol lists, and a venue's catalog from
//! what the server already holds, never a provider call. It is refused the CSV upload and the archive import, an
//! execution read, every other verb the command table closes, and a verb this server does not know. An `admin` device
//! on the same server reads all of it as before.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use vike_catalog::VenueInstrumentList;
use vike_datahub::catalog::{CATALOG_TTL, CatalogFn, CatalogLane, CatalogTable};
use vike_datahub::instrument_lists::write_list;
use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
use vike_datahub::test_support::device_stream;
use vike_datahub::test_support::start_history::bar_at;
use vike_datahub_client::archive::ImportTarget;
use vike_datahub_client::catalog::CatalogOutcome;
use vike_datahub_client::proto::{command_roles, request_kind};
use vike_datahub_client::refusals::RefusalDatahub;
use vike_datahub_client::upload::CsvUploadSpec;
use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey, Role, role_may};
use vike_hub_protocol::refusal::HubRefusal;
use vike_model::{Contract, EquitySample, Instrument, StorePlane};
use vike_secrets::operator_instrument_list::{
    OperatorInstrumentList, write_operator_instrument_list,
};
use vike_secrets::{CredentialScope, CredentialStore, StoreLocation};

/// A keyed server holding a bar series and an equity series, okx's kept list with one row the operator added by hand,
/// the operator's own binance list, and a catalog table whose two providers count their calls.
struct Served {
    addr: SocketAddr,
    calls: Arc<AtomicUsize>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

fn row(venue: &str, symbol: &str) -> Instrument {
    Instrument::new(
        Venue::from_word(venue).expect("a venue word"),
        symbol,
        "BTC",
        "USDT",
        Contract::CryptoSpot,
    )
}

fn counting(venue: &str, calls: &Arc<AtomicUsize>) -> (String, CatalogFn) {
    let (calls, of) = (Arc::clone(calls), venue.to_string());
    let listed: CatalogFn = Box::new(move || {
        calls.fetch_add(1, Ordering::SeqCst);
        Ok(vec![row(&of, "BTCUSDT")])
    });
    (venue.to_string(), listed)
}

fn serve(devices: [(&DeviceKey, &str); 2]) -> Served {
    let settings = tempfile::tempdir().expect("temp");
    let instruments = tempfile::tempdir().expect("temp");
    vike_secrets::create_store(Some(settings.path().to_str().expect("utf-8"))).expect("a store");
    let kept = VenueInstrumentList {
        venue: "okx".into(),
        refreshed_ms: Some(1_794_124_800_000),
        truncated: false,
        last_error: None,
        last_try_ms: Some(1_794_124_800_000),
        instruments: vec![row("okx", "BTC-USDT"), row("okx", "HAND-USDT")],
        added_by_operator: vec!["HAND-USDT".into()],
    };
    write_list(instruments.path(), &kept).expect("a kept list");
    let own = OperatorInstrumentList {
        venue: "binance".into(),
        fetched: "2026-12-11".into(),
        qualifier: "demo".into(),
        instruments: vec![row("binance", "OWNUSDT")],
    };
    write_operator_instrument_list(settings.path(), &own).expect("the operator's list");

    let store = HistoryStoreMemory::new();
    let origin = SeriesOrigin::venue(Venue::Binance);
    let minute = BarInterval::from_word("1m").expect("an interval");
    store
        .append_bars(origin, "BTCUSDT", minute, &[bar_at(0), bar_at(1)], Some("bars"))
        .expect("bars");
    let sample = EquitySample {
        timestamp: 1_000,
        venue: vike_model::EquitySeries::from_word("binance").unwrap(),
        equity: 10_000.0,
        realized: 0.0,
        unrealized: 0.0,
        missing_prices: 0,
    };
    store.append_equity(origin, "acct", &[sample], Some("equity")).expect("equity");

    let calls = Arc::new(AtomicUsize::new(0));
    let table = CatalogTable::new(vec![counting("binance", &calls), counting("okx", &calls)]);
    let rows: HashMap<String, AccessEntry> = devices
        .into_iter()
        .map(|(key, role)| {
            let entry = AccessEntry {
                person: role.into(),
                device: "pc".into(),
                role: role.into(),
                public_key: key.public_key().to_vec(),
                revoked: false,
            };
            (key.key_id(), entry)
        })
        .collect();
    let lanes = ServerLanes {
        catalog: Some(Arc::new(CatalogLane::new(table, CATALOG_TTL))),
        settings_store: Some(CredentialStore::open(
            Some(StoreLocation::new(settings.path())),
            CredentialScope::Full,
        )),
        instruments: Some(instruments.path().to_path_buf()),
        ..ServerLanes::default()
    };
    let keys = keys().with_access(AccessList::new(move |id| rows.get(id).cloned()));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    thread::spawn(move || {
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
    Served { addr, calls, _dirs: (settings, instruments) }
}

fn kinds_listed(response: Response) -> Vec<StoreKindId> {
    match response {
        Response::SeriesList(ids) => ids.into_iter().map(|id| id.kind).collect(),
        Response::Inventory(rows) => rows.into_iter().map(|(id, _)| id.kind).collect(),
        other => panic!("{other:?}"),
    }
}

/// The okx rows and the operator's own lists an `InstrumentLists` answer carries.
fn lists(response: Response) -> (Vec<String>, usize) {
    match response {
        Response::InstrumentLists(reply) => {
            let okx = reply.venues.iter().find(|l| l.venue == "okx").expect("okx's list");
            (okx.instruments.iter().map(|i| i.raw_symbol.clone()).collect(), reply.operator.len())
        }
        other => panic!("{other:?}"),
    }
}

fn catalog(response: Response) -> Vec<String> {
    match response {
        Response::VenueCatalog(listing) => match listing.outcome {
            CatalogOutcome::Listed { instruments, .. } => {
                instruments.into_iter().map(|i| i.raw_symbol).collect()
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

fn venue_catalog(venue: &str) -> Request {
    Request::VenueCatalog { venue: venue.into() }
}

/// **History, the catalog without the operator's rows, the symbol lists; nothing the table closes** (rows 9.3, 9.4 and
/// 9.5): a `backtester` reads bars, the store's catalog with no account-plane series, okx's kept list without the hand
/// row and without the operator's own lists, and its symbol lists. The CSV upload, the archive import, an execution
/// read, every verb the table closes and a verb this server does not know are each refused, and the connection goes on.
/// The `admin` beside it reads the equity series, the hand row and the operator's list.
///
/// MUTATION PROOF: skip `backtester_view::answer` in `handle_connection`; the backtester then reads the equity series,
/// the hand row and the operator's list, and this test fails on each.
#[test]
fn a_backtester_reads_history_and_the_catalog_without_the_operators_rows_and_nothing_closed() {
    let (backtester, _) = DeviceKey::generate().expect("a device key");
    let (admin, _) = DeviceKey::generate().expect("a device key");
    let hub = serve([(&backtester, "backtester"), (&admin, "admin")]);
    let mut b = device_stream(hub.addr, &backtester, Scope::Write);
    let mut a = device_stream(hub.addr, &admin, Scope::Write);

    let bars = Request::LoadBars {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        start: None,
        end: None,
        limit: None,
        source: None,
        columns: None,
        resample_to: None,
        market: None,
    };
    match exchange(&mut b, &bars) {
        Response::Bars(bars) => assert_eq!(bars.len(), 2, "history is read"),
        other => panic!("{other:?}"),
    }
    let of_binance = Request::InventoryOf {
        kinds: vec![StoreKindId::Bar, StoreKindId::Equity],
        venues: vec![SeriesOrigin::venue(Venue::Binance)],
    };
    for verb in [Request::ListSeries, Request::Inventory, of_binance] {
        let (cut, whole) =
            (kinds_listed(exchange(&mut b, &verb)), kinds_listed(exchange(&mut a, &verb)));
        assert_eq!(cut, [StoreKindId::Bar], "{verb:?}: the market plane alone");
        assert!(
            whole.contains(&StoreKindId::Equity),
            "{verb:?}: the admin's catalog is whole: {whole:?}"
        );
        assert!(whole.iter().any(|k| k.plane() == StorePlane::Account));
    }
    assert_eq!(
        lists(exchange(&mut b, &Request::InstrumentLists)),
        (vec!["BTC-USDT".to_string()], 0)
    );
    let of_okx = Request::InstrumentListsOfVenues { venues: vec!["okx".into()] };
    assert_eq!(lists(exchange(&mut b, &of_okx)), (vec!["BTC-USDT".to_string()], 0));
    let whole = (vec!["BTC-USDT".to_string(), "HAND-USDT".to_string()], 1);
    assert_eq!(
        lists(exchange(&mut a, &Request::InstrumentLists)),
        whole,
        "the admin's lists are whole"
    );
    assert!(
        matches!(exchange(&mut b, &Request::SymbolSets), Response::SymbolSets(_)),
        "its symbol lists"
    );

    let upload = Request::CsvUpload(CsvUploadSpec {
        target: ImportTarget {
            venue: "user".into(),
            symbol: "USDT-USD".into(),
            interval: "1d".into(),
            label: "rates".into(),
            file_format: Default::default(),
            columns: None,
            sparse: false,
            allow_coarse_grid: false,
        },
        bytes: 10,
        dry_run: true,
        head: false,
    });
    let mut closed: Vec<Request> = every_request()
        .into_iter()
        .filter(|r| !role_may(Role::Backtester, command_roles(r)))
        .collect();
    closed.push(upload);
    let named: Vec<&str> = closed.iter().map(request_kind).collect();
    for kind in
        ["CsvUpload", "ImportArchive", "ScanExecFills", "ScanEquity", "Backfill", "SeedSeries"]
    {
        assert!(named.contains(&kind), "the sweep covers {kind}: {named:?}");
    }
    for verb in &closed {
        let kind = request_kind(verb);
        match exchange(&mut b, verb) {
            Response::Error(why) => assert!(
                why.starts_with(kind) && why.ends_with("this connection holds the role backtester"),
                "{kind}: {why}"
            ),
            other => panic!("{kind} answered a backtester: {other:?}"),
        }
    }
    // A verb this server does not know (one a later client sends) is answered no data.
    write_frame(&mut b, &serde_json::json!({ "VerbOfALaterClient": { "venue": "binance" } }))
        .expect("write");
    let later = read_frame::<_, Response>(&mut b).expect("an answer");
    assert!(matches!(later, Response::Error(_)), "{later:?}");
    assert!(matches!(exchange(&mut b, &Request::Ping), Response::Pong), "the connection goes on");
}

/// **A `backtester`'s `VenueCatalog` never reaches a provider** (row 9.3: the venue catalog from a cache): okx is
/// answered its kept list cut of the hand row, `cached`, and binance, which the server holds nothing of, is refused
/// `datahub.catalog.not_held` with no call. Once the `admin` lists binance (ONE call), the backtester reads that memo:
/// still one call, however often it asks.
///
/// MUTATION PROOF: answer a backtester's `VenueCatalog` with `venue_catalog_verb` (the route's); its first binance ask
/// then calls the provider, and the count is 1 before the admin asks.
#[test]
fn a_backtesters_venue_catalog_is_answered_from_what_the_server_holds() {
    let (backtester, _) = DeviceKey::generate().expect("a device key");
    let (admin, _) = DeviceKey::generate().expect("a device key");
    let hub = serve([(&backtester, "backtester"), (&admin, "admin")]);
    let mut b = device_stream(hub.addr, &backtester, Scope::Write);
    let mut a = device_stream(hub.addr, &admin, Scope::Write);
    let calls = || hub.calls.load(Ordering::SeqCst);

    match exchange(&mut b, &venue_catalog("okx")) {
        Response::VenueCatalog(listing) => match listing.outcome {
            CatalogOutcome::Listed { instruments, cached, truncated } => {
                let rows: Vec<&str> = instruments.iter().map(|i| i.raw_symbol.as_str()).collect();
                assert_eq!(rows, ["BTC-USDT"], "the kept list without the hand row");
                assert!(cached && !truncated);
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    let not_held: HubRefusal = RefusalDatahub::CatalogNotHeld { venue: "binance".into() }.into();
    for _ in 0..3 {
        match exchange(&mut b, &venue_catalog("binance")) {
            Response::Error(why) => assert_eq!(why, not_held.text),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(calls(), 0, "a backtester's ask reaches no provider");

    assert_eq!(catalog(exchange(&mut a, &venue_catalog("binance"))), ["BTCUSDT"]);
    assert_eq!(calls(), 1, "the admin's ask lists the venue");
    for _ in 0..5 {
        assert_eq!(catalog(exchange(&mut b, &venue_catalog("binance"))), ["BTCUSDT"]);
    }
    assert_eq!(calls(), 1, "a warm memo: no call");
}
