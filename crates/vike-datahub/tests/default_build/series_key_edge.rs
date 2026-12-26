//! A read's series key is judged once at the datahub's door (`crates/vike-datahub/src/server/series_key.rs`'s
//! `refuse_a_hostile_series_key`): every read verb that names a series by its words answers the store's query
//! refusal for a name the store would refuse to write, before the store is asked and before the name is interned,
//! and a well-formed name (a builder-dex `:` one included) still reads.

use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use vike_data::{HistoryStore, HistoryStoreError, HistoryStoreMemory, SeriesId};
use vike_datahub::test_support::{exchange, spawn_server};
use vike_datahub_client::proto::{Request, Response};
use vike_datahub_client::refusals::RefusalDatahub;
use vike_hub_protocol::frame::write_frame;
use vike_hub_protocol::refusal::HubRefusal;
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, StoreKindId, Venue};
use vike_paths::store_path::{
    MAX_SYMBOL_BYTES, refuse_a_path_hostile_symbol, store_name_of_user_name,
};

/// The required store verbs [`Asked`] was asked: only the door test serves it, so nothing else moves it.
static ASKED: AtomicUsize = AtomicUsize::new(0);

fn asked(verb: &'static str) -> HistoryStoreError {
    ASKED.fetch_add(1, Ordering::SeqCst);
    HistoryStoreError::Query(format!("the store was asked {verb}"))
}

/// A store that counts every required verb it is asked and answers none.
struct Asked;

impl HistoryStore for Asked {
    vike_data::hist_store_stubs!(refuse(asked): all);
}

/// A connection that reads the refusal frame, so a refusal arrives with its id.
fn reader(store: Arc<dyn HistoryStore + Send + Sync>) -> TcpStream {
    let mut stream = TcpStream::connect(spawn_server(store)).expect("connect");
    write_frame(
        &mut stream,
        &vike_hub_protocol::handshake::HandshakeFrame::Reads {
            features: vec![vike_hub_protocol::features::FEATURE_REFUSAL_FRAME.to_string()],
        },
    )
    .expect("Reads");
    stream
}

/// Every read verb whose series key is a symbol, each naming `name` there.
fn reads_naming(name: &str) -> Vec<Request> {
    let (venue, s) = (|| "binance".to_string(), || name.to_string());
    let (start, end, limit, columns) = (Some(0), Some(1), None, None);
    let id = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(Venue::Binance),
        name,
        BarInterval::from_word("1m"),
    );
    vec![
        Request::LoadBars {
            venue: venue(),
            symbol: s(),
            interval: "1m".into(),
            start,
            end,
            limit,
            source: None,
            columns,
            resample_to: None,
            market: None,
        },
        Request::ScanQuotes {
            venue: venue(),
            symbol: s(),
            start,
            end,
            limit,
            source: None,
            columns,
            market: None,
        },
        Request::ScanTrades {
            venue: venue(),
            symbol: s(),
            start,
            end,
            limit,
            columns,
            market: None,
        },
        Request::ScanBookUpdates {
            venue: venue(),
            symbol: s(),
            start,
            end,
            limit,
            columns,
            market: None,
        },
        Request::ScanDepth { venue: venue(), symbol: s(), start, end, limit, columns },
        Request::ScanCohort { venue: "hyperliquid".into(), asset: s(), start, end, limit, columns },
        Request::ScanPerpMetrics { venue: venue(), symbol: s(), start, end, limit, columns },
        Request::ScanTexts { text_kind: "news".into(), collector: s(), start, end, limit, columns },
        Request::ScanChain { venue: "deribit".into(), underlying: s(), start, end, limit, columns },
        Request::ScanFinancialFacts {
            venue: "sec".into(),
            symbol: s(),
            start,
            end,
            limit,
            columns,
        },
        Request::ScanInstitutionalHoldings {
            venue: "sec".into(),
            symbol: s(),
            start,
            end,
            limit,
            columns,
        },
        Request::ScanTextScores {
            text_kind: "news".into(),
            model_name: s(),
            start,
            end,
            limit,
            columns,
        },
        Request::ScanForecasts { venue: venue(), symbol: s(), start, end, limit, columns },
        Request::ScanEquity { venue: venue(), symbol: s(), start, end, limit, columns },
        Request::ScanExecFills {
            venue: venue(),
            symbol: s(),
            start,
            end,
            limit,
            columns,
            quote_rates: false,
        },
        Request::ScanExecOrders { venue: venue(), symbol: s(), start, end, limit, columns },
        Request::PropertiesAsOf { venue: venue(), symbol: s(), timestamp: 1 },
        Request::ScanProperties { venue: venue(), symbol: s(), start, end },
        Request::ExecutionSeries { venue: None, symbol: Some(s()), start, end },
        Request::SeriesFacts { id: id.clone() },
        Request::SeriesDays {
            venue: venue(),
            source: None,
            symbol: s(),
            interval: Some("1m".into()),
            start,
            end,
            kind: None,
        },
        Request::TradeOrdinal { venue: venue(), symbol: s(), at: 1 },
        Request::SeriesGaps { id },
        Request::StrategyFundingHistory { venue: venue(), symbol: s(), start: 0, end: 1 },
        Request::StrategyInputBars {
            venue: venue(),
            symbol: s(),
            interval: "1m".into(),
            source: None,
            start: 0,
            end: 1,
            columns,
        },
        Request::StrategySymbolFacts { venue: venue(), symbol: s() },
        Request::StrategyForecasts { venue: venue(), symbol: s(), start: 0, end: 1, columns },
        Request::StrategyPerpMetrics { venue: venue(), symbol: s(), start: 0, end: 1 },
    ]
}

/// The reads whose key carries a group or a `source=` lane, each naming `word` there.
fn reads_naming_a_group_or_lane(word: &str) -> Vec<(Request, String)> {
    let binance = SeriesOrigin::venue(Venue::Binance);
    let grouped = SeriesId::grouped(StoreKindId::Book, binance, word);
    let mut sourced = SeriesId::per_symbol(StoreKindId::Quote, binance, "BTCUSDT", None);
    sourced.source = Some(word.to_string());
    let group = refuse_a_path_hostile_symbol(word).expect_err("a refused group");
    let lane =
        vike_data::store::store_kind::refuse_an_unknown_lane(word).expect_err("a refused lane");
    let bars = Request::LoadBars {
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        start: Some(0),
        end: Some(1),
        limit: None,
        source: Some(word.to_string()),
        columns: None,
        resample_to: None,
        market: None,
    };
    vec![
        (Request::SeriesFacts { id: grouped.clone() }, group.clone()),
        (Request::SeriesGaps { id: grouped }, group),
        (Request::SeriesFacts { id: sourced }, lane.clone()),
        (bars, lane),
    ]
}

/// Names the store refuses as a series key: a separator in any position, either separator around `..`, a rooted or
/// drive-rooted name, a NUL and one byte more than a directory name holds.
fn refused_names() -> Vec<String> {
    let mut names: Vec<String> = [
        "../series-key-edge",
        "series-key-edge/../x",
        "series-key-edge\\..\\x",
        "/series-key-edge",
        "C:\\series-key-edge",
        "series-key\0edge",
    ]
    .map(String::from)
    .into();
    names.push("e".repeat(MAX_SYMBOL_BYTES + 1));
    names
}

fn the_door_refusal(why: String) -> HubRefusal {
    HubRefusal::from(RefusalDatahub::from(&HistoryStoreError::Query(why)))
}

#[test]
fn a_refused_series_key_is_answered_at_the_door_and_never_reaches_the_store_or_the_interner() {
    let mut stream = reader(Arc::new(Asked));
    let mut cases = Vec::new();
    for name in refused_names() {
        let why =
            refuse_a_path_hostile_symbol(&store_name_of_user_name(&name)).expect_err("refused");
        for request in reads_naming(&name) {
            cases.push((request, the_door_refusal(why.clone())));
        }
        for (request, why) in reads_naming_a_group_or_lane(&name) {
            cases.push((request, the_door_refusal(why)));
        }
    }
    for (request, expected) in &cases {
        match exchange(&mut stream, request) {
            Response::Refused(refusal) => assert_eq!(&refusal, expected, "{request:?}"),
            other => panic!("{request:?} was answered {other:?}, not the door's refusal"),
        }
    }
    assert_eq!(ASKED.load(Ordering::SeqCst), 0, "a refused key reached the store");
    for name in refused_names() {
        assert!(!Symbol::is_interned(&name), "a refused key was interned: {name:?}");
    }
}

/// The names this workspace stores, a builder-dex one (its `:` stored as `-`) among them, read their stored bars
/// back over the wire, through the client's bar read and the strategy lane's.
#[test]
fn a_name_in_its_existing_forms_still_reads_its_bars() {
    const NAMES: [&str; 4] = ["XYZ:TSLAUSDC.P", "BTCUSDT.P", "BTC-1JAN27-100000-C", "EUR_USD"];
    let store = HistoryStoreMemory::new();
    let one_minute = BarInterval::from_word("1m").expect("1m");
    let bars = [vike_marketdata::test_support::flat_bar_unit_volume(60_000, 1.0)];
    for name in NAMES {
        store
            .append_bars(SeriesOrigin::venue(Venue::Hyperliquid), name, one_minute, &bars, None)
            .expect("append");
    }
    let mut stream = reader(Arc::new(store));
    for name in NAMES {
        let load = Request::LoadBars {
            venue: "hyperliquid".into(),
            symbol: name.into(),
            interval: "1m".into(),
            start: None,
            end: None,
            limit: None,
            source: None,
            columns: None,
            resample_to: None,
            market: None,
        };
        let input = Request::StrategyInputBars {
            venue: "hyperliquid".into(),
            symbol: name.into(),
            interval: "1m".into(),
            source: None,
            start: 0,
            end: 120_000,
            columns: None,
        };
        for read in [load, input] {
            match exchange(&mut stream, &read) {
                Response::Bars(bars) => assert_eq!(bars.len(), 1, "{read:?}"),
                other => panic!("{read:?}: {other:?}"),
            }
        }
    }
}
