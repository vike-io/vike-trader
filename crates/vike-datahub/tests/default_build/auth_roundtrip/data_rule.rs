//! Section 9: the box's data rule on the data plane (the research cloud's row 9.2, `config.backtester_closed_data`):
//! a `backtester` device is refused a closed provider's bars and the account's rows by name, the refusal frame's id
//! `data.rule.*`, never an empty answer, and its listings leave them out; an `admin` device reads and lists them; and a
//! box with no row closes nothing but the account series a `backtester` names by id or kind, which no rule opens.

use std::collections::HashMap;
use std::sync::Mutex;

use super::*;
use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
use vike_datahub::test_support::device_stream;
use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
use vike_model::DataRule;

/// The research cloud's row, as an example: every account kind, and three providers.
const CLOUD: &str =
    "exec_fill,exec_order,exec_forecast,exec_funding,equity,databento,tardis,alpaca";

/// Two daily AAPL bars under alpaca and under binance: an admitted read answers rows, never an empty list.
fn seeded() -> HistoryStoreMemory {
    let store = HistoryStoreMemory::new();
    let day = BarInterval::from_word("1d").expect("an interval");
    let bar = |timestamp: i64| vike_marketdata::Bar {
        timestamp,
        open: 1.0,
        high: 2.0,
        low: 0.5,
        close: 1.5,
        volume: 3.0,
        symbol: None,
    };
    for venue in [Venue::Alpaca, Venue::Binance] {
        let origin = SeriesOrigin::venue(venue);
        store.append_bars(origin, "AAPL", day, &[bar(0), bar(86_400_000)], None).expect("seed");
    }
    store
}

/// The rows of a bar answer, `None` for any other answer.
fn rows(response: &Response) -> Option<usize> {
    match response {
        Response::Bars(bars) => Some(bars.len()),
        _ => None,
    }
}

/// A keyed server whose access list holds `key` under `role`, its connections judged by `rule`.
fn spawn_ruled(key: &DeviceKey, role: &str, rule: DataRule) -> SocketAddr {
    let rows = Mutex::new(HashMap::from([(
        key.key_id(),
        AccessEntry {
            person: "alice".into(),
            device: "macbook".into(),
            role: role.into(),
            public_key: key.public_key().to_vec(),
            revoked: false,
        },
    )]));
    let list = AccessList::new(move |key_id| rows.lock().unwrap().get(key_id).cloned());
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(seeded());
    let lanes = ServerLanes { backtester_rule: rule, ..ServerLanes::default() };
    thread::spawn(move || {
        let hub_keys = Some(keys().with_access(list));
        let _ = serve_with_lanes(
            listener,
            store,
            None,
            hub_keys,
            None,
            None,
            lanes,
            None,
            ServerTimings::PRODUCTION,
        );
    });
    addr
}

/// A device connection under `role` that reads the refusal frame, so a refusal arrives with its id.
fn connect(role: &str, rule: DataRule) -> TcpStream {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let mut stream = device_stream(spawn_ruled(&key, role, rule), &key, Scope::Read);
    write_frame(
        &mut stream,
        &HandshakeFrame::Reads {
            features: vec![vike_hub_protocol::features::FEATURE_REFUSAL_FRAME.to_string()],
        },
    )
    .expect("Reads");
    stream
}

fn bars(venue: &str) -> Request {
    Request::LoadBars {
        venue: venue.into(),
        symbol: "AAPL".into(),
        interval: "1d".into(),
        start: Some(0),
        end: Some(86_400_000),
        limit: None,
        source: None,
        columns: None,
        resample_to: None,
        market: None,
    }
}

fn fills() -> Request {
    Request::ScanExecFills {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        start: None,
        end: None,
        limit: None,
        columns: None,
        quote_rates: false,
    }
}

/// The id of a refusal frame, `None` for any other answer.
fn refusal_id(response: &Response) -> Option<&str> {
    match response {
        Response::Refused(refusal) => Some(refusal.id.as_str()),
        _ => None,
    }
}

/// A `backtester` is refused a closed provider's bars by the rule's own id, and the account's rows (the command table
/// refuses those first: either way it is a refusal, never rows); an open provider's bars are served.
#[test]
fn a_backtester_is_refused_closed_data_by_name() {
    let mut s = connect("backtester", DataRule::parse(CLOUD).expect("the row reads"));
    let answer = exchange(&mut s, &bars("alpaca"));
    assert_eq!(refusal_id(&answer), Some("data.rule.provider_closed"), "{answer:?}");
    let answer = exchange(&mut s, &fills());
    assert!(matches!(answer, Response::Refused(_)), "the account's rows are refused: {answer:?}");
    let answer = exchange(&mut s, &bars("binance"));
    assert_eq!(rows(&answer), Some(2), "an open provider's bars are served: {answer:?}");
}

/// An `admin` device (the owner's) reads what the box closes to a `backtester`.
#[test]
fn an_admin_is_not_judged_by_the_backtesters_rule() {
    let mut s = connect("admin", DataRule::parse(CLOUD).expect("the row reads"));
    assert_eq!(rows(&exchange(&mut s, &bars("alpaca"))), Some(2));
    let answer = exchange(&mut s, &fills());
    assert!(refusal_id(&answer).is_none_or(|id| !id.starts_with("data.rule.")), "{answer:?}");
}

/// A box with no row closes nothing: a `backtester`'s read of any provider is served.
#[test]
fn no_row_closes_nothing() {
    let mut s = connect("backtester", DataRule::default());
    assert_eq!(rows(&exchange(&mut s, &bars("alpaca"))), Some(2));
}

/// **A `backtester` reads no account series by its id or its kind, whatever the box's rule**: `SeriesFacts`,
/// `SeriesGaps` and `SeriesDays` of an `exec_fill` series (the operator's own fills: their first and last timestamps,
/// row counts and gaps, for a guessed venue and symbol) are refused `datahub.backtester.account_series` on a box with
/// no row, while its market reads still reach the store; an `admin`'s read of the same reaches the store.
///
/// MUTATION PROOF: drop the account arms of `backtester_view::answer`; the backtester's reads then reach the store.
#[test]
fn a_backtester_is_refused_an_account_series_by_id_or_kind_whatever_the_rule() {
    let binance = SeriesOrigin::venue(Venue::Binance);
    let own_fills = SeriesId::per_symbol(StoreKindId::ExecFill, binance, "BTCUSDT", None);
    let days = |kind| Request::SeriesDays {
        venue: "binance".into(),
        source: None,
        symbol: "BTCUSDT".into(),
        interval: None,
        start: None,
        end: None,
        kind: Some(kind),
    };
    let account = Some("datahub.backtester.account_series");
    let mut b = connect("backtester", DataRule::default());
    for verb in [
        Request::SeriesFacts { id: own_fills.clone() },
        Request::SeriesGaps { id: own_fills.clone() },
        days(StoreKindId::ExecFill),
        days(StoreKindId::Equity),
    ] {
        let answer = exchange(&mut b, &verb);
        assert_eq!(refusal_id(&answer), account, "{verb:?}: {answer:?}");
    }
    let market = SeriesId::per_symbol(StoreKindId::Bar, binance, "AAPL", None);
    let answer = exchange(&mut b, &Request::SeriesFacts { id: market });
    assert_ne!(refusal_id(&answer), account, "a market series reaches the store: {answer:?}");
    let answer = exchange(&mut b, &days(StoreKindId::Trade));
    assert!(matches!(answer, Response::SeriesDays(_)), "{answer:?}");

    let mut a = connect("admin", DataRule::default());
    let answer = exchange(&mut a, &days(StoreKindId::ExecFill));
    assert!(
        matches!(answer, Response::SeriesDays(_)),
        "the admin's read reaches the store: {answer:?}"
    );
    let answer = exchange(&mut a, &Request::SeriesFacts { id: own_fills });
    assert_ne!(refusal_id(&answer), account, "{answer:?}");
}

/// The providers of the series a listing answer names, in order.
fn providers_listed(response: Response) -> Vec<&'static str> {
    match response {
        Response::SeriesList(ids) => ids.into_iter().map(|id| id.venue.word()).collect(),
        Response::Inventory(rows) => rows.into_iter().map(|(id, _)| id.venue.word()).collect(),
        other => panic!("{other:?}"),
    }
}

/// **A `backtester`'s listings leave out what its rule closes** (the owner's question of 2026-12-14: why see a closed
/// source at all): its series list and its inventory name binance's bars and not alpaca's, and alpaca's catalog,
/// named, is refused by the rule's id; an `admin` device and a box with no row list both providers.
#[test]
fn a_backtesters_listings_leave_out_a_closed_provider() {
    let cloud = || DataRule::parse(CLOUD).expect("the row reads");
    let mut s = connect("backtester", cloud());
    assert_eq!(providers_listed(exchange(&mut s, &Request::ListSeries)), ["binance"]);
    assert_eq!(providers_listed(exchange(&mut s, &Request::Inventory)), ["binance"]);
    let answer = exchange(&mut s, &Request::VenueCatalog { venue: "alpaca".into() });
    assert_eq!(refusal_id(&answer), Some("data.rule.provider_closed"), "{answer:?}");
    for mut open in [connect("admin", cloud()), connect("backtester", DataRule::default())] {
        for verb in [Request::ListSeries, Request::Inventory] {
            let mut listed = providers_listed(exchange(&mut open, &verb));
            listed.sort_unstable();
            assert_eq!(listed, ["alpaca", "binance"], "{verb:?}");
        }
    }
}
