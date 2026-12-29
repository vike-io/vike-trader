use std::io::Cursor;

use crate::proto::*;
use vike_hub_protocol::access::{ROLES, Role, role_may};
use vike_hub_protocol::auth::{Scope, VerbScope, scope_admits};
use vike_hub_protocol::conn::ReplyWait;
use vike_hub_protocol::features::{
    FEATURE_GATEWAY_STATUS, advertised_market_data_venues, market_data_venue_feature,
};
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::plane::Plane;
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;
use vike_model::StoreKindId;
use vike_model::StreamLabel;
use vike_model::Venue;

/// The variant each request maps to, through a match with NO `_` arm — so a new verb fails to
/// COMPILE here until it is given a row, and then fails
/// [`every_verb_is_classified_and_names_itself_by_its_wire_tag`] until it is given a sample. The number is the
/// variant's declaration index, which is its WIRE CODE for good ([`every_verb_crosses_msgpack_as_its_pinned_code`]).
fn variant_index(r: &Request) -> usize {
    match r {
        Request::Ping => 0,
        Request::LoadBars { .. } => 1,
        Request::ScanQuotes { .. } => 2,
        Request::ScanTrades { .. } => 3,
        Request::ScanBookUpdates { .. } => 4,
        Request::ScanDepth { .. } => 5,
        Request::ScanCohort { .. } => 6,
        Request::ScanPerpMetrics { .. } => 7,
        Request::ScanTexts { .. } => 8,
        Request::ScanChain { .. } => 9,
        Request::ScanFinancialFacts { .. } => 10,
        Request::ScanInstitutionalHoldings { .. } => 11,
        Request::ScanTextScores { .. } => 12,
        Request::ScanForecasts { .. } => 13,
        Request::ScanEquity { .. } => 14,
        Request::ScanExecFills { .. } => 15,
        Request::ScanExecOrders { .. } => 16,
        Request::PropertiesAsOf { .. } => 17,
        Request::ListSeries => 18,
        Request::Inventory => 19,
        Request::ExecutionSeries { .. } => 20,
        Request::SeriesFacts { .. } => 21,
        Request::SeriesDays { .. } => 22,
        Request::TradeOrdinal { .. } => 23,
        Request::SeriesGaps { .. } => 24,
        Request::Coverage => 25,
        Request::Backfill { .. } => 26,
        Request::ListBackfills => 27,
        Request::CancelBackfill { .. } => 28,
        Request::HistoryChannels => 29,
        Request::GatewayStatus => 30,
        Request::GatewayLinks { .. } => 31,
        Request::CredentialsChanged { .. } => 32,
        Request::ImportArchive(_) => 33,
        Request::FetchArchive(_) => 34,
        Request::SeedSeries { .. } => 35,
        Request::VenueCatalog { .. } => 36,
        Request::OptionsChain { .. } => 37,
        Request::OptionsRefresh { .. } => 38,
        Request::NewsFeed { .. } => 39,
        Request::EconomicCalendar { .. } => 40,
        Request::EquityCalendar { .. } => 41,
        Request::DeleteSeries { .. } => 42,
        Request::MarketDataSubscribe { .. } => 43,
        Request::MarketDataUpdate { .. } => 44,
        Request::StrategyOpen { .. } => 45,
        Request::StrategyFundingHistory { .. } => 46,
        Request::StrategyInputBars { .. } => 47,
        Request::StrategySymbolFacts { .. } => 48,
        Request::StrategyForecasts { .. } => 49,
        Request::StrategyPerpMetrics { .. } => 50,
        Request::CsvUpload(_) => 51,
        Request::CsvUploadChunk { .. } => 52,
        Request::CsvUploadEnd => 53,
        Request::SymbolSets => 54,
        Request::SetSymbolSet { .. } => 55,
        Request::DeleteSymbolSet { .. } => 56,
        Request::InstrumentLists => 57,
        Request::InstrumentListsOfVenues { .. } => 58,
        Request::KeptRowsOfVenues { .. } => 59,
        Request::RefreshInstrumentLists { .. } => 60,
        Request::OperatorInstruments { .. } => 61,
        Request::SplitWarnings => 62,
        Request::LiveFamilyTokens => 63,
        Request::ExecutionStreamOpen { .. } => 64,
        Request::ExecutionStreams => 65,
        Request::ExecutionAccountPositions { .. } => 66,
        Request::ImportExecFills { .. } => 67,
        Request::Status => 68,
        Request::InventoryOf { .. } => 69,
        Request::ScanProperties { .. } => 70,
    }
}

/// How many [`Request`] variants [`variant_index`] numbers.
const REQUEST_VARIANTS: usize = 71;

/// The execution stream's open, as a tradehub sends it.
fn execution_stream_open() -> Request {
    Request::ExecutionStreamOpen {
        journal_id: "0123456789abcdef0123456789abcdef".to_string(),
        tradehub: "prod".to_string(),
        oldest_sequence: 1,
        head_sequence: 9,
    }
}

/// One sample of EVERY [`Request`] variant.
fn one_of_every_request() -> Vec<Request> {
    let series = || {
        SeriesId::per_symbol(
            StoreKindId::Bar,
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::from_word("1h"),
        )
    };
    let venue = "binance".to_string();
    let symbol = "BTCUSDT".to_string();
    let market_data = crate::market::MarketDataSpec {
        venue: "binance".to_string(),
        symbol: "BTCUSDT".to_string(),
        lane: StreamLabel::Trades,
        depth_levels: None,
    };
    vec![
        Request::Ping,
        Request::LoadBars {
            venue: venue.clone(),
            symbol: symbol.clone(),
            interval: "1h".to_string(),
            start: None,
            end: None,
            limit: None,
            source: None,
            columns: None,
            resample_to: None,
            market: None,
        },
        Request::ScanQuotes {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            source: None,
            columns: None,
            market: None,
        },
        Request::ScanTrades {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            columns: None,
            market: None,
        },
        Request::ScanBookUpdates {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            columns: None,
            market: None,
        },
        Request::ScanDepth {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanCohort {
            venue: venue.clone(),
            asset: "BTC".to_string(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanPerpMetrics {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanTexts {
            text_kind: "news".to_string(),
            collector: "rss".to_string(),
            start: None,
            end: Some(1),
            limit: None,
            columns: None,
        },
        Request::ScanChain {
            venue: venue.clone(),
            underlying: "BTCUSDT".to_string(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanFinancialFacts {
            venue: "sec".to_string(),
            symbol: "0000320193".to_string(),
            start: None,
            end: Some(1),
            limit: None,
            columns: None,
        },
        Request::ScanInstitutionalHoldings {
            venue: "sec".to_string(),
            symbol: "0001067983".to_string(),
            start: None,
            end: Some(1),
            limit: None,
            columns: None,
        },
        Request::ScanTextScores {
            text_kind: "news".to_string(),
            model_name: "finbert".to_string(),
            start: None,
            end: Some(1),
            limit: None,
            columns: None,
        },
        Request::ScanForecasts {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: Some(1),
            limit: None,
            columns: None,
        },
        Request::ScanEquity {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::ScanExecFills {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            columns: None,
            quote_rates: false,
        },
        Request::ScanExecOrders {
            venue: venue.clone(),
            symbol: symbol.clone(),
            start: None,
            end: None,
            limit: None,
            columns: None,
        },
        Request::PropertiesAsOf { venue: venue.clone(), symbol: symbol.clone(), timestamp: 0 },
        Request::ListSeries,
        Request::Inventory,
        Request::ExecutionSeries {
            venue: Some(venue.clone()),
            symbol: None,
            start: Some(0),
            end: Some(1),
        },
        Request::SeriesFacts { id: series() },
        Request::SeriesGaps { id: series() },
        Request::SeriesDays {
            venue: venue.clone(),
            source: None,
            symbol: symbol.clone(),
            interval: Some("1h".to_string()),
            start: Some(0),
            end: Some(1),
            kind: None,
        },
        Request::TradeOrdinal { venue: venue.clone(), symbol: symbol.clone(), at: 0 },
        Request::Coverage,
        Request::Backfill {
            venue: venue.clone(),
            symbol: symbol.clone(),
            interval: "1h".to_string(),
            start: 0,
            end: 1,
            market: None,
        },
        Request::ImportArchive(crate::archive::ImportSpec {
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
        Request::FetchArchive(crate::archive_fetch::FetchSpec {
            format: "dukascopy-bi5".to_string(),
            dataset: "EURUSD".to_string(),
            from_day: 0,
            to_day: 0,
            go: false,
            concurrency: 8,
        }),
        Request::SeedSeries {
            venue: venue.clone(),
            symbol: symbol.clone(),
            interval: "1h".to_string(),
            class: None,
        },
        Request::VenueCatalog { venue: venue.clone() },
        Request::DeleteSeries {
            selector: SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance)),
            produced_by: Some("klines:".to_string()),
            dry_run: true,
        },
        Request::MarketDataSubscribe { specs: vec![market_data.clone()] },
        Request::MarketDataUpdate {
            session: crate::market::MarketDataSessionId(7),
            add: vec![market_data],
            remove: vec![],
        },
        Request::ListBackfills,
        Request::CancelBackfill { venue, symbol, interval: "1h".to_string() },
        Request::HistoryChannels,
        Request::GatewayStatus,
        Request::GatewayLinks {
            since_ms: 1,
            route: Some("bybit#DEMO".to_string()),
            venue: Some("bybit".to_string()),
        },
        Request::CredentialsChanged { account: 7 },
        Request::OptionsChain {
            venue: "deribit".to_string(),
            underlying: "BTC".to_string(),
            expiries: vec!["2026-06-26".to_string()],
        },
        Request::OptionsRefresh { venue: "deribit".to_string() },
        Request::NewsFeed { if_generation: Some(3) },
        Request::EconomicCalendar { if_generation: None },
        Request::EquityCalendar { week_start: "2026-10-12".to_string(), if_generation: Some(9) },
        Request::StrategyOpen {
            venue: "hyperliquid".to_string(),
            network: Some("testnet".to_string()),
        },
        Request::StrategyFundingHistory {
            venue: "binance".to_string(),
            symbol: "BTCUSDT.P".to_string(),
            start: 1,
            end: 2,
        },
        Request::StrategyInputBars {
            venue: "binance".to_string(),
            symbol: "USDT-USD".to_string(),
            interval: "1d".to_string(),
            source: Some("user-coinbase".to_string()),
            start: 1,
            end: 2,
            columns: Some(BarColumnsBody::Plain),
        },
        Request::StrategySymbolFacts {
            venue: "polymarket".to_string(),
            symbol: "71321045679252212594626385532706912750332728571942532289631379312455583992563"
                .to_string(),
        },
        Request::StrategyForecasts {
            venue: "binance".to_string(),
            symbol: "BTCUSDT".to_string(),
            start: 1,
            end: 2,
            columns: None,
        },
        Request::StrategyPerpMetrics {
            venue: "binance".to_string(),
            symbol: "BTCUSDT.P".to_string(),
            start: 1,
            end: 2,
        },
        Request::CsvUpload(crate::upload::CsvUploadSpec {
            target: crate::archive::ImportTarget {
                venue: "user".to_string(),
                symbol: "USDT-USD".to_string(),
                interval: "1d".to_string(),
                label: "coinbase".to_string(),
                file_format: vike_data::csv_bars::CsvBarsFormatWords::default(),
                columns: None,
                sparse: false,
                allow_coarse_grid: false,
            },
            bytes: 10,
            dry_run: true,
            head: false,
        }),
        Request::CsvUploadChunk { text: "ts,close\n".to_string() },
        Request::CsvUploadEnd,
        Request::SymbolSets,
        Request::SetSymbolSet {
            set: vike_data::datasets::SymbolSet {
                name: "Crypto Majors".to_string(),
                symbols: vec!["BTCUSDT".to_string(), "ETHUSDT".to_string()],
                provider: "binance".to_string(),
                interval: "1m".to_string(),
                benchmark: String::new(),
                user: true,
            },
        },
        Request::DeleteSymbolSet { name: "Crypto Majors".to_string() },
        Request::InstrumentLists,
        Request::InstrumentListsOfVenues { venues: vec!["binance".to_string()] },
        Request::KeptRowsOfVenues {
            venues: vec!["binance".to_string(), "bybit".to_string()],
            known: [("binance".to_string(), "ab".repeat(32))].into(),
            names: [("bybit".to_string(), vec!["BTCUSDT.P".to_string()])].into(),
        },
        Request::RefreshInstrumentLists { venue: Some("binance".to_string()) },
        Request::OperatorInstruments {
            venue: "ig".to_string(),
            add: vec!["EURUSD".to_string()],
            remove: Vec::new(),
            stated: None,
        },
        Request::SplitWarnings,
        Request::LiveFamilyTokens,
        execution_stream_open(),
        Request::ExecutionStreams,
        Request::ExecutionAccountPositions { at_or_before_ms: 1_794_124_800_000 },
        Request::ImportExecFills {
            venue: "binance".to_string(),
            symbol: "BTCUSDT".to_string(),
            export: "[]".to_string(),
        },
        Request::Status,
        Request::InventoryOf {
            kinds: vec![StoreKindId::Bar, StoreKindId::PerpMetrics],
            venues: vec![SeriesOrigin::venue(Venue::Binance)],
        },
        Request::ScanProperties {
            venue: "binance".to_string(),
            symbol: "BTCUSDT".to_string(),
            start: Some(0),
            end: None,
        },
    ]
}

/// A request's WIRE TAG, read off its encoding — the externally-tagged key, or the bare string of a
/// unit variant.
fn wire_tag(r: &Request) -> String {
    match serde_json::to_value(r).expect("every request encodes") {
        serde_json::Value::String(s) => s,
        serde_json::Value::Object(m) => {
            assert_eq!(m.len(), 1, "an externally-tagged request has ONE outer key: {m:?}");
            m.keys().next().expect("one key").clone()
        }
        other => panic!("a request encoded as neither a tag nor a tagged object: {other}"),
    }
}

/// ⚠ **A NEW VERB CANNOT BE MISSED.** [`variant_index`] has no `_` arm, so a variant added to
/// [`Request`] fails to compile until it is numbered; this test then fails until the sample set
/// carries it — and for every sample it holds the exhaustive classifiers to one rule a compiler cannot
/// check: [`request_kind`] names the verb by the tag the WIRE carries, the one an operator can grep a
/// capture for. ([`required_scope`] is exhaustive by construction; WHICH arm it chose is pinned verb by
/// verb in
/// `crates/vike-datahub/tests/default_build/auth_roundtrip/scope_split.rs`'s
/// `the_verb_scope_classification_is_pinned` and, for this crate's newest verb, below.)
#[test]
fn every_verb_is_classified_and_names_itself_by_its_wire_tag() {
    let samples = one_of_every_request();
    let mut seen = [false; REQUEST_VARIANTS];
    for r in &samples {
        let i = variant_index(r);
        assert!(i < REQUEST_VARIANTS, "REQUEST_VARIANTS is stale: {r:?} maps to {i}");
        seen[i] = true;
        assert_eq!(request_kind(r), wire_tag(r), "request_kind must name the WIRE tag: {r:?}");
        // Exhaustive and total: neither may panic on any variant.
        let _ = (required_scope(r), reply_wait(r));
    }
    let missing: Vec<usize> = (0..REQUEST_VARIANTS).filter(|i| !seen[*i]).collect();
    assert!(missing.is_empty(), "variant indices with no sample: {missing:?}");
}

/// ⚠ **EVERY VERB'S WIRE CODE IS PINNED** (`vike_hub_protocol::wire_code`): a msgpack body names a verb by its code,
/// and the code is the variant's declaration index, held here twice: equal to [`variant_index`]'s number, and read
/// back by the enum's DERIVED serde (`Request::deserialize`, which numbers the variants by declaration), so a stray
/// call of it on msgpack still reads the right verb.
#[test]
fn every_verb_crosses_msgpack_as_its_pinned_code() {
    use vike_hub_protocol::wire_code::CodedEnum;
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        assert_eq!(r.wire_code() as usize, variant_index(&r), "{kind}");
        let packed = rmp_serde::to_vec_named(&r).expect("msgpack");
        let derived = Request::deserialize(&mut rmp_serde::Deserializer::new(&packed[..]))
            .unwrap_or_else(|e| panic!("{kind}: the derived serde reads its code: {e}"));
        let json = |r: &Request| serde_json::to_value(r).expect("json");
        assert_eq!(json(&derived), json(&r), "{kind}");
    }
}

/// ⚠ **A MSGPACK VERB OF THIS PLANE IS STILL NAMED AT THE BACKTEST DAEMON**: it carries its code, not its name, and
/// `vike_hub_protocol::plane`'s roster holds each data verb's code, so the wrong-plane refusal names it as it names
/// a JSON one. Every verb but the two both daemons serve.
#[test]
fn a_msgpack_verb_is_named_by_its_code_at_the_other_daemon() {
    use vike_hub_protocol::frame::{BodyCodec, encode_frame};
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        let frame = encode_frame(BodyCodec::Msgpack, &r).expect("encodes");
        let named = vike_hub_protocol::plane::foreign_verb(&frame[4..], Plane::Backtest);
        let shared = matches!(r, Request::Ping | Request::Status);
        assert_eq!(named, (!shared).then_some(kind), "{kind}");
    }
}

/// The tags serde itself says this enum has, off the `expected one of ...` list of an unknown tag. That
/// list is what a daemon of this plane refuses a frame with, so reading it here means the test sees the
/// enum the wire sees, and no sample list can go stale.
fn the_enums_own_tags() -> Vec<String> {
    let err = serde_json::from_str::<Request>(r#""__no_such_verb__""#)
        .expect_err("an unknown tag does not decode")
        .to_string();
    assert!(err.contains("unknown variant `__no_such_verb__`"), "{err}");
    let list = err.split("expected one of").nth(1).expect("serde lists the variants");
    list.split('`').skip(1).step_by(2).map(str::to_string).collect()
}

/// ⚠ **THE WRONG-PLANE REFUSAL STANDS ON THIS.** The BACKTEST daemon names a verb of this plane only if
/// the tag is on `vike_hub_protocol::plane`'s roster, and that roster cannot name this enum's variants by
/// itself. So: this enum's tags are exactly that roster plus `Ping` and `Status`, which both daemons serve (the
/// handshake frames are `vike_hub_protocol::handshake`'s, in no daemon's enum). A verb added here without its row
/// would be answered `undecodable` by the other daemon, a parse failure where an operator is owed the address.
#[test]
fn this_enum_is_the_data_planes_roster_and_the_shared_frames() {
    let mut own = the_enums_own_tags();
    own.sort();
    let mut roster: Vec<String> = Plane::Data.verbs().iter().map(|v| v.to_string()).collect();
    roster.push("Ping".to_string());
    roster.push("Status".to_string());
    roster.sort();
    assert_eq!(own, roster);
}

/// [`row_read_verb`] names a verb of THIS enum, and no verb reads two kinds.
#[test]
fn every_row_read_is_one_of_this_enums_verbs_and_reads_one_kind() {
    let own = the_enums_own_tags();
    let mut reads: Vec<&str> = StoreKindId::ALL.iter().filter_map(|&k| row_read_verb(k)).collect();
    for verb in &reads {
        assert!(own.iter().any(|t| t == *verb), "{verb} is no verb of this enum");
    }
    let named = reads.len();
    reads.sort_unstable();
    reads.dedup();
    assert_eq!(reads.len(), named, "a verb named for two kinds");
}

/// ⚠ WHAT SERDE DOES WITH A VERB OF THE OTHER PLANE, the fact the refusal is built on: it is an `Err`
/// naming the tag, for a unit tag and a tagged object alike, never a panic and never a default.
#[test]
fn a_verb_of_the_other_plane_does_not_decode_here() {
    for body in [&br#""ListStrategies""#[..], br#"{"RunBacktest":"[data]"}"#] {
        let err = serde_json::from_slice::<Request>(body).expect_err("not this enum's").to_string();
        assert!(err.contains("unknown variant"), "{err}");
    }
    assert_eq!(
        vike_hub_protocol::plane::foreign_verb(br#""ListStrategies""#, Plane::Data),
        Some("ListStrategies")
    );
}

/// ⚠ WHICH VERBS WAIT UNBOUNDED, pinned verb by verb over the full sample set: [`reply_wait`] is
/// exhaustive, so a new verb cannot compile without a class, but WHICH class it got is a judgement.
/// A verb moved INTO `Unbounded` parks its caller on a dead link; one moved OUT clips a live
/// backfill or import at 300 s.
#[test]
fn only_the_client_sized_verbs_wait_unbounded() {
    let unbounded = [
        "Backfill",
        "ImportArchive",
        "FetchArchive",
        "CsvUploadEnd",
        "OperatorInstruments",
        "RefreshInstrumentLists",
    ];
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        let expected = match kind {
            k if unbounded.contains(&k) => ReplyWait::Unbounded,
            _ => ReplyWait::Bounded,
        };
        assert_eq!(reply_wait(&r), expected, "{kind}");
    }
}

/// ⚠ THE ARCHIVE IMPORT'S THREE CLASSIFIERS, asserted rather than trusted to the compiler: it
/// WRITES the data daemon's store, so it is a DATA-plane verb, it is Control-scoped for the
/// reasons `required_scope`'s arm carries, and it names itself by its wire tag.
#[test]
fn the_import_verb_is_a_control_scoped_data_verb() {
    let r = Request::ImportArchive(crate::archive::ImportSpec {
        format: "dukascopy-bi5".to_string(),
        dataset: "EURUSD".to_string(),
        from_day: None,
        to_day: None,
        bars: vec![],
        dry_run: true,
        verify: false,
        replace_holed: false,
        target: None,
    });
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Write);
    assert_eq!(request_kind(&r), "ImportArchive");
    // ...and an Observe credential may not send it, while a Control one may.
    assert!(!scope_admits(Scope::Read, required_scope(&r)));
    assert!(scope_admits(Scope::Write, required_scope(&r)));
}

/// ⚠ THE CSV UPLOAD'S THREE VERBS (decision 0272): data-plane verbs an OBSERVE key may send, which is
/// the whole point of them (the PC holds no Control key), and a Trade key may not. The import, the
/// backfill and the delete stay Control: the upload widened no other verb.
#[test]
fn the_upload_verbs_are_observe_scoped_data_verbs_and_nothing_else_moved() {
    let upload: Vec<Request> = one_of_every_request()
        .into_iter()
        .filter(|r| request_kind(r).starts_with("CsvUpload"))
        .collect();
    assert_eq!(upload.len(), 3);
    for r in &upload {
        assert!(Plane::Data.verbs().contains(&request_kind(r)), "{r:?}");
        assert_eq!(required_scope(r), VerbScope::Read, "{r:?}");
        assert!(scope_admits(Scope::Read, required_scope(r)), "an observe key may upload");
        assert!(!scope_admits(Scope::Trade, required_scope(r)), "a lane key may not");
    }
    for r in one_of_every_request() {
        if matches!(
            request_kind(&r),
            "Backfill" | "ImportArchive" | "FetchArchive" | "DeleteSeries"
        ) {
            assert!(!scope_admits(Scope::Read, required_scope(&r)), "{r:?} stays Control");
        }
    }
}

/// **The Read verbs that WRITE, by name over the whole sample set** (decision 0288 item 4): the seed and the
/// upload's three, and every one of them a Read verb (a Write verb is re-checked by its scope already). A hub
/// re-reads a device's row before each, so a write that slips onto the Read side without joining the list
/// would outlive a revoke.
#[test]
fn the_read_side_writes_are_the_seed_and_the_upload() {
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        let writes = matches!(kind, "SeedSeries" | "CsvUpload" | "CsvUploadChunk" | "CsvUploadEnd");
        assert_eq!(writes_under_read_scope(&r), writes, "{kind}");
        if writes {
            assert_eq!(required_scope(&r), VerbScope::Read, "{kind}");
        }
    }
}

/// ⚠ THE BACKFILL REGISTRY'S TWO VERBS, asserted rather than trusted to the compiler —
/// `docs/decisions/0101-cancelling-a-backfill-is-a-control-verb-served-wherever-backfill-is.md`.
/// Both are DATA-plane (the registry is the data daemon's); the list is Observe and the cancel is
/// Control — an Observe key may see what the operator is fetching and may not stop any of it.
#[test]
fn the_backfill_registry_verbs_are_an_observe_list_and_a_control_cancel() {
    let list = Request::ListBackfills;
    let cancel = Request::CancelBackfill {
        venue: "oanda".to_string(),
        symbol: "EUR_USD".to_string(),
        interval: "5s".to_string(),
    };
    for r in [&list, &cancel] {
        assert!(Plane::Data.verbs().contains(&request_kind(r)), "{r:?}");
    }
    assert_eq!(required_scope(&list), VerbScope::Read);
    assert_eq!(required_scope(&cancel), VerbScope::Write);
    assert!(scope_admits(Scope::Read, required_scope(&list)));
    assert!(!scope_admits(Scope::Read, required_scope(&cancel)), "Observe must not cancel");
    assert!(scope_admits(Scope::Write, required_scope(&cancel)));
    assert_eq!(request_kind(&list), "ListBackfills");
    assert_eq!(request_kind(&cancel), "CancelBackfill");
}

/// The gatewayhub's state is an Observe-scoped, server-bounded data verb, a bare unit tag on the wire, and a
/// reply survives the frame codec both ways: one from a NEWER server keeps decoding (its extra field is
/// dropped), and a down gatewayhub's writes no `report` key at all.
/// The history is a read, it says its version-free feature, a row's absent numbers are absent on the wire, and a reply
/// from a newer datahub with a field this client has never heard of still reads.
#[test]
fn the_session_history_is_an_observe_scoped_verb_and_its_answer_round_trips() {
    use crate::gateway_links::GatewayLinksReply;
    use vike_model::LinkSessionRow;
    assert_eq!(FEATURE_GATEWAY_LINKS, "gateway_links");
    let ask = Request::GatewayLinks { since_ms: 5, route: None, venue: None };
    assert_eq!(required_scope(&ask), VerbScope::Read);
    assert_eq!(request_kind(&ask), "GatewayLinks");
    assert_eq!(
        serde_json::to_value(&ask).unwrap(),
        serde_json::json!({"GatewayLinks": {"since_ms": 5}})
    );

    let row = LinkSessionRow {
        venue: "aster".to_string(),
        route: vike_model::LinkRoute::read(vike_model::LinkPlane::Trade, "aster"),
        lane: "aster-userdata".to_string(),
        opened_ms: 1_000,
        closed_ms: Some(907_000),
        lived_s: Some(906.0),
        how: Some("server closed: 1000".to_string()),
        ours: false,
        next_open_s: Some(1.5),
    };
    let reply = GatewayLinksReply { rows: vec![row], truncated: false };
    let mut buffer = Vec::new();
    write_frame(&mut buffer, &Response::GatewayLinks(reply.clone())).unwrap();
    match read_frame::<_, Response>(&mut buffer.as_slice()).unwrap() {
        Response::GatewayLinks(got) => assert_eq!(got, reply),
        other => panic!("expected GatewayLinks, got {other:?}"),
    }
    let newer: GatewayLinksReply =
        serde_json::from_str(r#"{"rows":[],"a_field_from_the_future":1}"#).unwrap();
    assert!(newer.rows.is_empty() && !newer.truncated);
}

/// ⚠ THE CREDENTIALS RELAY (decision 0287): a data-plane verb only a CONTROL key sends (it bounces an account's trading
/// session at the gatewayhub, which no Observe key may), bounded, carrying a row id and NOTHING else on the wire, and its
/// reply survives the codec both ways: a down gatewayhub's words, and a reconnect's route keys.
#[test]
fn the_credentials_relay_is_a_control_scoped_bounded_data_verb_that_carries_a_row_id_alone() {
    use crate::gateway_status::CredentialsChangedReply;
    assert_eq!(FEATURE_CREDENTIALS_CHANGED, "credentials_changed");
    let r = Request::CredentialsChanged { account: 7 };
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Write);
    assert!(
        !scope_admits(Scope::Read, required_scope(&r)),
        "an Observe key may not bounce a session"
    );
    assert!(!scope_admits(Scope::Trade, required_scope(&r)), "nor the strategy lane's key");
    assert_eq!(reply_wait(&r), ReplyWait::Bounded);
    assert_eq!(
        serde_json::to_value(&r).unwrap(),
        serde_json::json!({"CredentialsChanged": {"account": 7}})
    );
    for reply in [
        CredentialsChangedReply {
            reached: false,
            reconnected: Vec::new(),
            error: Some("gatewayhub 127.0.0.1:47003: connection refused".to_string()),
        },
        CredentialsChangedReply {
            reached: true,
            reconnected: vec!["dukascopy".to_string()],
            error: None,
        },
    ] {
        let mut buffer = Vec::new();
        write_frame(&mut buffer, &Response::CredentialsChanged(reply.clone())).unwrap();
        match read_frame::<_, Response>(&mut buffer.as_slice()).unwrap() {
            Response::CredentialsChanged(got) => assert_eq!(got, reply),
            other => panic!("expected CredentialsChanged, got {other:?}"),
        }
    }
}

#[test]
fn the_gateway_status_read_is_an_observe_scoped_data_verb_and_its_answer_round_trips() {
    use crate::gateway_status::GatewayStatusReply;
    use vike_hub_protocol::status::{DaemonFact, DaemonStatus, FACT_CONNECTIONS};
    assert_eq!(FEATURE_GATEWAY_STATUS, "gateway_status");
    let r = Request::GatewayStatus;
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Read);
    assert!(scope_admits(Scope::Read, required_scope(&r)), "an Observe key may ask");
    assert_eq!(reply_wait(&r), ReplyWait::Bounded);
    assert_eq!(serde_json::to_value(&r).unwrap(), serde_json::json!("GatewayStatus"));

    let up = GatewayStatusReply {
        reached: true,
        error: None,
        status: Some(DaemonStatus {
            daemon: "gatewayhub".to_string(),
            build: "git 0123abcd clean".to_string(),
            started_ms: 1_000,
            uptime_ms: 3_600_000,
            ready: true,
            log_lines: None,
            facts: vec![DaemonFact::new(FACT_CONNECTIONS, 2_u32)],
        }),
        market_data_venues: vec!["binance".to_string()],
        credentialed_data_venues: Vec::new(),
        list_refusals: vec![vike_catalog::held_list::HeldListRefusal {
            venue: "oanda".to_string(),
            why: "oanda /v3/instruments: 401".to_string(),
            refusal_id: None,
            at_ms: 1_000,
        }],
    };
    let down = GatewayStatusReply {
        reached: false,
        error: Some("gatewayhub 127.0.0.1:7: cannot connect: refused".to_string()),
        status: None,
        market_data_venues: Vec::new(),
        credentialed_data_venues: Vec::new(),
        list_refusals: Vec::new(),
    };
    for reply in [up, down.clone()] {
        let mut buffer: Vec<u8> = Vec::new();
        write_frame(&mut buffer, &Response::GatewayStatus(reply.clone())).unwrap();
        match read_frame::<_, Response>(&mut Cursor::new(buffer)).unwrap() {
            Response::GatewayStatus(got) => assert_eq!(got, reply),
            other => panic!("expected GatewayStatus, got {other:?}"),
        }
    }
    let wire = serde_json::to_value(&down).unwrap();
    assert!(wire.get("status").is_none(), "{wire}");

    let newer: GatewayStatusReply =
        serde_json::from_value(serde_json::json!({"reached": false, "new_field": 1})).unwrap();
    assert_eq!((newer.reached, newer.error, newer.status), (false, None, None));

    // An older datahub's reply carries the daemon's word under `report`: decoded, and read as "said nothing".
    let older: GatewayStatusReply = serde_json::from_value(serde_json::json!({
        "reached": true, "report": {"epoch": 7, "started_ms": 1, "uptime_ms": 2, "connections": 0,
        "stream_sessions": 0, "fetches_running": 0},
    }))
    .unwrap();
    assert_eq!((older.reached, older.status), (true, None));
}

/// The daemon's status block: a verb BOTH data-plane daemons answer (on neither plane's roster, like `Ping`), read by
/// an Observe key, answered at once.
#[test]
fn the_status_read_is_an_observe_scoped_verb_of_both_planes() {
    let r = Request::Status;
    assert!(!Plane::Data.verbs().contains(&request_kind(&r)));
    assert!(!Plane::Backtest.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Read);
    assert_eq!(reply_wait(&r), ReplyWait::Bounded);
    assert!(!writes_under_read_scope(&r));
    assert_eq!(serde_json::to_value(&r).unwrap(), serde_json::json!("Status"));
}

/// ⚠ THE HISTORY-CHANNELS READ'S THREE CLASSIFIERS, asserted rather than trusted to the compiler —
/// `docs/decisions/0102-the-history-channels-read-is-an-observe-verb.md`. A DATA-plane verb (its
/// overlay is the data daemon's table, store and credential store), Observe-scoped, a bare unit tag
/// on the wire — and its answer, the client's own compiled table here, survives the frame codec.
#[test]
fn the_history_channels_read_is_an_observe_scoped_data_verb_and_its_answer_round_trips() {
    let r = Request::HistoryChannels;
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Read);
    assert!(scope_admits(Scope::Read, required_scope(&r)), "an Observe key may ask");
    assert_eq!(request_kind(&r), "HistoryChannels");
    assert_eq!(
        serde_json::to_value(&r).expect("encode"),
        serde_json::json!("HistoryChannels"),
        "the request names NOTHING — a bare unit tag"
    );

    let report = crate::history::compiled_report(1_790_899_200_000);
    let mut buffer: Vec<u8> = Vec::new();
    write_frame(&mut buffer, &Response::HistoryChannels(report.clone())).unwrap();
    match read_frame::<_, Response>(&mut Cursor::new(buffer)).unwrap() {
        Response::HistoryChannels(got) => assert_eq!(got, report),
        other => panic!("expected HistoryChannels, got {other:?}"),
    }
    assert_eq!(FEATURE_HISTORY_CHANNELS, "history_channels");
}

/// ⚠ THE ORDER-LIFECYCLE READ'S THREE CLASSIFIERS, asserted rather than trusted to the compiler: a
/// DATA-plane `HistoryStore` read (the data daemon's store), Observe-scoped like the six 0084 reads
/// beside it (it writes nothing), named by its wire tag — and its reply survives the frame codec.
#[test]
fn scan_execution_orders_is_a_data_plane_read() {
    let r = Request::ScanExecOrders {
        venue: "binance".to_string(),
        symbol: "BTCUSDT".to_string(),
        start: Some(1),
        end: Some(2),
        limit: Some(3),
        columns: None,
    };
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Read);
    assert!(scope_admits(Scope::Read, required_scope(&r)), "an Observe key may ask");
    assert_eq!(request_kind(&r), "ScanExecOrders");
}

/// `ScanChain` (the option-chain read a study asks through `HistoryStoreDatahub`) is a DATA-plane
/// read, Observe-scoped, bounded by the server's ceiling, named by its wire tag; its reply survives
/// the frame codec with an absent quote field still absent.
#[test]
fn scan_chain_is_an_observe_scoped_bounded_data_plane_read() {
    let r = Request::ScanChain {
        venue: "binance".to_string(),
        underlying: "BTCUSDT".to_string(),
        start: Some(1),
        end: Some(2),
        limit: Some(3),
        columns: None,
    };
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Read);
    assert!(scope_admits(Scope::Read, required_scope(&r)), "an Observe key may ask");
    assert_eq!(reply_wait(&r), ReplyWait::Bounded);
    assert_eq!(request_kind(&r), "ScanChain");

    let row = vike_data::ChainRow {
        ts: 1_698_022_799_999,
        underlying: "BTCUSDT".to_string(),
        instrument: "BTC-231027-33000-C".to_string(),
        expiry_ms: 1_698_393_600_000,
        strike: 33_000.0,
        kind: vike_marketdata::OptionKind::Call,
        bid: None,
        ask: Some(90.0),
        mark: Some(84.9),
        iv: Some(0.619_814_1),
        open_interest: Some(44.79),
        volume: Some(29.71),
        delta: Some(0.092_503_48),
        gamma: Some(0.000_081_87),
        theta: Some(-39.085_070_11),
        vega: Some(5.412_608_25),
    };
    let mut buf = Vec::new();
    write_frame(&mut buf, &Response::Chain(vec![row.clone()])).unwrap();
    match read_frame::<_, Response>(&mut Cursor::new(buf)).unwrap() {
        Response::Chain(back) => assert_eq!(back, vec![row]),
        other => panic!("expected Chain, got {other:?}"),
    }
}

/// ⚠ THE OPTIONS-CHAIN VERB'S THREE CLASSIFIERS, asserted rather than trusted to the compiler: the
/// DATA daemon serves it (it links the venue bridge and runs the poll), it is Observe-scoped for
/// the catalog's reason (`required_scope`'s arm), and it names itself by its wire tag — and both of
/// its frames survive the codec, every outcome of the reply included.
#[test]
fn the_options_chain_verb_is_an_observe_scoped_data_verb_and_its_frames_round_trip() {
    use crate::options::{OptionsChainOutcome, OptionsChainReply, OptionsRefusal};
    let r = Request::OptionsChain {
        venue: "deribit".to_string(),
        underlying: "BTC".to_string(),
        expiries: vec!["2026-06-26".to_string(), "2026-07-31".to_string()],
    };
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Read);
    assert!(scope_admits(Scope::Read, required_scope(&r)), "an Observe key may ask");
    assert_eq!(request_kind(&r), "OptionsChain");
    assert_eq!(FEATURE_OPTIONS_CHAIN, "options_chain");

    let mut buffer: Vec<u8> = Vec::new();
    write_frame(&mut buffer, &r).unwrap();
    match read_frame::<_, Request>(&mut Cursor::new(buffer)).unwrap() {
        Request::OptionsChain { venue, underlying, expiries } => {
            assert_eq!((venue.as_str(), underlying.as_str()), ("deribit", "BTC"));
            assert_eq!(expiries, ["2026-06-26", "2026-07-31"]);
        }
        other => panic!("expected OptionsChain, got {other:?}"),
    }

    let mut chains = vike_marketdata::OptionChainSet {
        default_expiry: "2026-06-26".to_string(),
        ..Default::default()
    };
    chains.expiries.push(vike_marketdata::OptionChainExpiry {
        date: "2026-06-26".to_string(),
        dte: 3,
        label: "26 Jun".to_string(),
    });
    for outcome in [
        OptionsChainOutcome::Chains(chains),
        OptionsChainOutcome::NotArmed,
        OptionsChainOutcome::Refused(OptionsRefusal::UnknownVenue {
            supported: vec!["deribit".to_string()],
        }),
        OptionsChainOutcome::Refused(OptionsRefusal::UnknownUnderlying {
            supported: vec!["BTC".to_string()],
        }),
        OptionsChainOutcome::Refused(OptionsRefusal::TooManyExpiries { max: 8 }),
        OptionsChainOutcome::Refused(OptionsRefusal::NotReady { why: "warming".to_string() }),
    ] {
        // The served set rides every outcome, in canonical order — and SOL (the USDC book) with it.
        let served = match outcome {
            OptionsChainOutcome::NotArmed => Vec::new(),
            _ => vec!["BTC".to_string(), "ETH".to_string(), "SOL".to_string()],
        };
        let reply = OptionsChainReply {
            venue: "deribit".into(),
            underlying: "BTC".into(),
            served_underlyings: served,
            outcome,
        };
        let mut buffer: Vec<u8> = Vec::new();
        write_frame(&mut buffer, &Response::OptionsChain(reply.clone())).unwrap();
        match read_frame::<_, Response>(&mut Cursor::new(buffer)).unwrap() {
            Response::OptionsChain(got) => assert_eq!(got, reply),
            other => panic!("expected OptionsChain, got {other:?}"),
        }
    }
    // ...and the field is ON the wire under its own name, so a client can read it off any reply.
    let reply = OptionsChainReply {
        venue: "deribit".into(),
        underlying: "SOL".into(),
        served_underlyings: vec!["BTC".into(), "ETH".into(), "SOL".into()],
        outcome: OptionsChainOutcome::NotArmed,
    };
    let doc = serde_json::to_value(Response::OptionsChain(reply)).expect("encode");
    assert_eq!(
        doc["OptionsChain"]["served_underlyings"],
        serde_json::json!(["BTC", "ETH", "SOL"]),
        "{doc}"
    );
}

/// ⚠ THE OPTIONS LISTING'S REFRESH, its classifiers asserted rather than trusted to the compiler: a
/// DATA verb, Observe-scoped (the gatewayhub bounds the venue read, `required_scope`'s arm), bounded,
/// named by its wire tag, and its frames pinned to their exact bytes (the request's golden and the
/// reply's), which a rename of a tag or a field reddens.
#[test]
fn the_options_refresh_verb_is_an_observe_scoped_data_verb_and_its_frames_are_pinned() {
    let r = Request::OptionsRefresh { venue: "deribit".to_string() };
    assert!(Plane::Data.verbs().contains(&request_kind(&r)));
    assert_eq!(required_scope(&r), VerbScope::Read);
    assert!(scope_admits(Scope::Read, required_scope(&r)), "an Observe key may ask");
    assert_eq!(reply_wait(&r), ReplyWait::Bounded);
    assert_eq!(request_kind(&r), "OptionsRefresh");
    assert_eq!(FEATURE_OPTIONS_REFRESH, "options_refresh");
    assert_eq!(
        serde_json::to_string(&r).expect("encode"),
        r#"{"OptionsRefresh":{"venue":"deribit"}}"#
    );
    let reply = Response::OptionsRefreshed {
        venue: "deribit".to_string(),
        underlyings: vec!["BTC".to_string(), "ETH".to_string(), "SOL".to_string()],
    };
    assert_eq!(
        serde_json::to_string(&reply).expect("encode"),
        r#"{"OptionsRefreshed":{"venue":"deribit","underlyings":["BTC","ETH","SOL"]}}"#
    );
    let mut buffer: Vec<u8> = Vec::new();
    write_frame(&mut buffer, &reply).unwrap();
    match read_frame::<_, Response>(&mut Cursor::new(buffer)).unwrap() {
        Response::OptionsRefreshed { venue, underlyings } => {
            assert_eq!((venue.as_str(), underlyings.len()), ("deribit", 3));
        }
        other => panic!("expected OptionsRefreshed, got {other:?}"),
    }
}

/// ⚠ THE THREE TOOL-FEED VERBS' CLASSIFIERS, asserted rather than trusted to the compiler: the DATA
/// daemon serves them, an Observe key may ask, the reply wait is the server-bounded class (cache
/// reads), each names itself by its wire tag, and the frames — every outcome of every reply
/// included — survive the codec.
#[test]
fn the_tool_feed_verbs_are_observe_scoped_server_bounded_data_verbs_and_their_frames_round_trip() {
    use crate::tool_feeds::{
        CalendarEconomicEvent, CalendarEconomicReply, CalendarEquityDividendRow,
        CalendarEquityEarningsRow, CalendarEquityIpoRow, CalendarEquityReply, DatahubPollOutcome,
        DatahubPollRefusal, NewsItem, NewsReply,
    };
    assert_eq!(FEATURE_TOOL_FEEDS, "tool_feeds");
    let requests = [
        (Request::NewsFeed { if_generation: Some(4) }, "NewsFeed"),
        (Request::EconomicCalendar { if_generation: None }, "EconomicCalendar"),
        (
            Request::EquityCalendar {
                week_start: "2026-10-12".to_string(),
                if_generation: Some(1),
            },
            "EquityCalendar",
        ),
    ];
    for (r, kind) in requests {
        assert!(Plane::Data.verbs().contains(&kind), "{kind}");
        assert_eq!(required_scope(&r), VerbScope::Read, "{kind}");
        assert!(scope_admits(Scope::Read, required_scope(&r)), "an Observe key may ask: {kind}");
        assert_eq!(reply_wait(&r), ReplyWait::Bounded, "{kind}");
        assert_eq!(request_kind(&r), kind);
        let mut buffer: Vec<u8> = Vec::new();
        write_frame(&mut buffer, &r).unwrap();
        let back = read_frame::<_, Request>(&mut Cursor::new(buffer)).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&r).unwrap());
    }
    // an absent `if_generation` decodes as None: a client that never held one may omit the key
    let bare: Request = serde_json::from_value(serde_json::json!({"NewsFeed": {}})).unwrap();
    assert!(matches!(bare, Request::NewsFeed { if_generation: None }));

    fn outcomes<T: Clone>(rows: Vec<T>) -> Vec<DatahubPollOutcome<T>> {
        vec![
            DatahubPollOutcome::Snapshot {
                rows,
                fetched_at_ms: 1_760_000_000_000,
                generation: 12,
                sources_ok: 15,
                sources_total: 16,
                cadence_secs: 300,
            },
            DatahubPollOutcome::Snapshot {
                rows: Vec::new(),
                fetched_at_ms: 1,
                generation: 1,
                sources_ok: 0,
                sources_total: 1,
                cadence_secs: 0,
            },
            DatahubPollOutcome::Unchanged { generation: 12 },
            DatahubPollOutcome::Warming,
            DatahubPollOutcome::NotConfigured { key_name: "FINNHUB_API_KEY".to_string() },
            DatahubPollOutcome::NotArmed,
            DatahubPollOutcome::Refused(DatahubPollRefusal::WeekOutOfRange {
                allowed_from: "2026-10-05".to_string(),
                allowed_to: "2026-10-19".to_string(),
            }),
        ]
    }
    fn round_trip(response: Response) {
        let mut buffer: Vec<u8> = Vec::new();
        write_frame(&mut buffer, &response).unwrap();
        let back = read_frame::<_, Response>(&mut Cursor::new(buffer)).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(&response).unwrap());
        match (&response, &back) {
            (Response::NewsFeed(a), Response::NewsFeed(b)) => assert_eq!(a, b),
            (Response::EconomicCalendar(a), Response::EconomicCalendar(b)) => assert_eq!(a, b),
            (Response::EquityCalendar(a), Response::EquityCalendar(b)) => assert_eq!(a, b),
            other => panic!("the variant changed on the wire: {other:?}"),
        }
    }
    let news = NewsItem {
        source: "CoinDesk".to_string(),
        title: "BTC rallies".to_string(),
        summary: "A summary.".to_string(),
        url: "https://example.test/a".to_string(),
        market: "crypto".to_string(),
        tags: vec!["Markets".to_string()],
        timestamp_ms: 1_760_000_000_000,
    };
    let event = CalendarEconomicEvent {
        timestamp_ms: 1_760_000_000_000,
        currency: "USD".to_string(),
        title: "CPI".to_string(),
        impact: "High".to_string(),
        forecast: "0.3%".to_string(),
        previous: "0.2%".to_string(),
        actual: String::new(),
    };
    let earn = CalendarEquityEarningsRow {
        date: "2026-10-13".to_string(),
        symbol: "JPM".to_string(),
        hour: "Pre-mkt".to_string(),
        eps_est: "4.80".to_string(),
        eps_act: "5.00".to_string(),
        surprise: "+4.2%".to_string(),
    };
    let div = CalendarEquityDividendRow {
        date: "2026-10-14".to_string(),
        symbol: "KO".to_string(),
        pay_date: "2026-11-01".to_string(),
        amount: "0.51 $".to_string(),
        yield_percent: "3.00%".to_string(),
        freq: "Quarterly".to_string(),
    };
    let ipo = CalendarEquityIpoRow {
        date: "2026-10-15".to_string(),
        symbol: "NEW".to_string(),
        company: "New Co".to_string(),
        exchange: "NASDAQ".to_string(),
        price: "$18.00".to_string(),
        shares: "10,000,000".to_string(),
        status: "Upcoming".to_string(),
    };
    for outcome in outcomes(vec![news]) {
        round_trip(Response::NewsFeed(NewsReply { outcome }));
    }
    for outcome in outcomes(vec![event]) {
        round_trip(Response::EconomicCalendar(CalendarEconomicReply { outcome }));
    }
    for ((earnings, dividends), ipos) in
        outcomes(vec![earn]).into_iter().zip(outcomes(vec![div])).zip(outcomes(vec![ipo]))
    {
        round_trip(Response::EquityCalendar(CalendarEquityReply { earnings, dividends, ipos }));
    }
}

/// **Who may call each verb, per authenticated scope**: every verb of the sample set against every
/// `Scope`. `Scope::Trade` is not a superset in either direction (it sends the strategy lane's verbs and the
/// execution stream's open and nothing else, no other read, no backfill, no handshake frame, and no other scope
/// sends them), and `Scope::Account` sends nothing.
#[test]
fn who_may_call_each_verb_is_pinned_per_scope() {
    const WRITE: [&str; 11] = [
        "Backfill",
        "CancelBackfill",
        "ImportArchive",
        "FetchArchive",
        "DeleteSeries",
        "SetSymbolSet",
        "DeleteSymbolSet",
        "RefreshInstrumentLists",
        "OperatorInstruments",
        "CredentialsChanged",
        "ImportExecFills",
    ];
    let kinds: Vec<&str> = one_of_every_request().iter().map(request_kind).collect();
    for w in WRITE {
        assert!(kinds.contains(&w), "the sample set lacks the Write verb {w}");
    }
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        let callers: &[Scope] = match kind {
            "StrategyOpen"
            | "StrategyFundingHistory"
            | "StrategyInputBars"
            | "StrategySymbolFacts"
            | "StrategyForecasts"
            | "StrategyPerpMetrics"
            | "ExecutionStreamOpen" => &[Scope::Trade],
            k if WRITE.contains(&k) => &[Scope::Write],
            _ => &[Scope::Read, Scope::Write],
        };
        for authed in [Scope::Read, Scope::Write, Scope::Account, Scope::Trade] {
            let admitted = scope_admits(authed, required_scope(&r));
            assert_eq!(admitted, callers.contains(&authed), "{authed:?} {kind}");
        }
    }
}

/// **The trade key reaches the strategy lane and the execution stream's open, and nothing else**: the lane's
/// open, its four store reads (stored funding, an input's bars, the published forecasts, the perp metrics) and a
/// paper account's symbol facts, plus the stream's open, the tradehub's executions into the store. Data-plane verbs
/// whose replies the server bounds, and no scope but `Trade` may send any of them: over the whole sample set, so an
/// eighth verb that slips into the `Trade` scope (or one of these that slips out of it) fails here by name. The
/// stream's status read is NOT one: an Observe key reads it.
#[test]
fn the_trade_key_reaches_only_the_strategy_lane_and_the_execution_stream() {
    const LANE: [&str; 7] = [
        "StrategyOpen",
        "StrategyFundingHistory",
        "StrategyInputBars",
        "StrategySymbolFacts",
        "StrategyForecasts",
        "StrategyPerpMetrics",
        "ExecutionStreamOpen",
    ];
    let trade_verbs: Vec<&str> = one_of_every_request()
        .iter()
        .filter(|r| required_scope(r) == VerbScope::Trade)
        .map(request_kind)
        .collect();
    assert_eq!(trade_verbs, LANE, "the lane's six verbs and the stream's open");
    let status = Request::ExecutionStreams;
    assert_eq!(required_scope(&status), VerbScope::Read);
    assert!(scope_admits(Scope::Read, required_scope(&status)), "an Observe key reads the cursors");
    assert!(!scope_admits(Scope::Trade, required_scope(&status)), "the trade key does not");
    assert!(!writes_under_read_scope(&status), "a read writes nothing");
    assert_eq!(reply_wait(&status), ReplyWait::Bounded);
    assert!(Plane::Data.verbs().contains(&request_kind(&status)));
    // ...and so is the read of the accounts' position snapshots, the account report's opening.
    let positions = Request::ExecutionAccountPositions { at_or_before_ms: 1 };
    assert_eq!(required_scope(&positions), VerbScope::Read);
    assert!(!writes_under_read_scope(&positions), "a read writes nothing");
    assert_eq!(reply_wait(&positions), ReplyWait::Bounded);
    assert!(Plane::Data.verbs().contains(&request_kind(&positions)));

    let open = Request::StrategyOpen { venue: "binance".to_string(), network: None };
    let funding = Request::StrategyFundingHistory {
        venue: "binance".to_string(),
        symbol: "BTCUSDT.P".to_string(),
        start: 0,
        end: 1,
    };
    let input = Request::StrategyInputBars {
        venue: "binance".to_string(),
        symbol: "BTCUSDT".to_string(),
        interval: "1h".to_string(),
        source: None,
        start: 0,
        end: 1,
        columns: None,
    };
    let facts =
        Request::StrategySymbolFacts { venue: "polymarket".to_string(), symbol: "1".to_string() };
    let forecasts = Request::StrategyForecasts {
        venue: "binance".to_string(),
        symbol: "BTCUSDT".to_string(),
        start: 0,
        end: 1,
        columns: None,
    };
    let perp_metrics = Request::StrategyPerpMetrics {
        venue: "binance".to_string(),
        symbol: "BTCUSDT.P".to_string(),
        start: 0,
        end: 1,
    };
    let stream = execution_stream_open();
    assert!(!writes_under_read_scope(&stream), "a Trade verb, re-checked by its scope");
    for r in [&open, &funding, &input, &facts, &forecasts, &perp_metrics, &stream] {
        assert!(Plane::Data.verbs().contains(&request_kind(r)), "the data daemon serves {r:?}");
        assert_eq!(reply_wait(r), ReplyWait::Bounded);
        for authed in [Scope::Read, Scope::Write, Scope::Account] {
            assert!(!scope_admits(authed, required_scope(r)), "{authed:?} must not send {r:?}");
        }
        assert!(scope_admits(Scope::Trade, required_scope(r)));
    }
    assert_eq!(request_kind(&open), "StrategyOpen");
    assert_eq!(request_kind(&funding), "StrategyFundingHistory");
    assert_eq!(request_kind(&input), "StrategyInputBars");
    assert_eq!(request_kind(&facts), "StrategySymbolFacts");
    assert_eq!(request_kind(&forecasts), "StrategyForecasts");
    assert_eq!(request_kind(&perp_metrics), "StrategyPerpMetrics");
    assert_eq!(request_kind(&stream), "ExecutionStreamOpen");
    // ...and a Trade connection can send NOTHING else (a handshake frame included).
    for r in one_of_every_request() {
        let sendable = scope_admits(Scope::Trade, required_scope(&r));
        assert_eq!(sendable, LANE.contains(&request_kind(&r)), "{r:?}");
    }
}

/// **The open's bytes**: no `network` key on the main network (so a peer that predates the field reads
/// the same frame), the word on a test network, and the reply carries the heartbeat it states.
#[test]
fn the_strategy_lane_open_and_its_reply_have_the_bytes_the_lane_speaks() {
    let main = Request::StrategyOpen { venue: "binance".to_string(), network: None };
    assert_eq!(
        serde_json::to_string(&main).expect("encodes"),
        r#"{"StrategyOpen":{"venue":"binance"}}"#
    );
    let test = Request::StrategyOpen {
        venue: "hyperliquid".to_string(),
        network: Some(vike_model::VenueNetwork::Testnet.word().to_string()),
    };
    assert_eq!(
        serde_json::to_string(&test).expect("encodes"),
        r#"{"StrategyOpen":{"venue":"hyperliquid","network":"testnet"}}"#
    );
    for r in [&main, &test] {
        let back: Request =
            serde_json::from_str(&serde_json::to_string(r).expect("encodes")).expect("decodes");
        assert_eq!(serde_json::to_value(&back).unwrap(), serde_json::to_value(r).unwrap());
    }
    let reply = Response::StrategyOpened { session: 3, heartbeat_ms: 5_000 };
    assert_eq!(
        serde_json::to_string(&reply).expect("encodes"),
        r#"{"StrategyOpened":{"session":3,"heartbeat_ms":5000}}"#
    );
    match serde_json::from_str::<Response>(
        r#"{"StrategyOpened":{"session":3,"heartbeat_ms":5000}}"#,
    ) {
        Ok(Response::StrategyOpened { session: 3, heartbeat_ms: 5_000 }) => {}
        other => panic!("{other:?}"),
    }
}

/// The per-venue lane entry round-trips through its pair, reads ONE prefix and never a `market_data_venue=`
/// one, and the lane's feature strings are whole-string distinct from the market-data plane's.
#[test]
fn the_strategy_venue_feature_round_trips_and_is_not_the_market_data_venue_entry() {
    let features = vec![
        strategy_venue_feature("binance"),
        market_data_venue_feature("okx"),
        "strategy_venue=  ".to_string(),
        strategy_venue_feature("hyperliquid"),
        FEATURE_STRATEGY_LANE.to_string(),
    ];
    assert_eq!(advertised_strategy_venues(&features), vec!["binance", "hyperliquid"]);
    assert_eq!(
        advertised_market_data_venues(&features),
        vec!["okx"],
        "the market data reader never sees a lane entry"
    );
    for lane in [
        FEATURE_STRATEGY_LANE_QUOTES,
        FEATURE_STRATEGY_LANE_BARS,
        FEATURE_STRATEGY_LANE_TICKS,
        FEATURE_STRATEGY_LANE_BOOK,
    ] {
        assert_ne!(lane, FEATURE_STRATEGY_LANE);
        assert!(lane.starts_with(FEATURE_STRATEGY_LANE), "{lane}");
    }
    assert!(!FEATURE_STRATEGY_LANE.starts_with(FEATURE_STRATEGY_VENUE_PREFIX));
}

/// Every frame of this protocol in each of the hub codec's forms (`vike_hub_protocol::features::FEATURE_WIRE_MSGPACK`).
#[path = "wire_forms_tests.rs"]
#[cfg(test)]
mod wire_forms_tests;

/// **The command table, role by role, as the owner's verb table says** (decision 0288's amendment of 2026-12-10):
/// `reader` sends the Read verbs, `trader` and `admin` the Read and Write verbs, nobody the strategy lane's, and
/// `backtester` exactly the 31 the table opens (history, the store's catalog, the venues' instrument lists, its own
/// symbol lists, the status block; the lists opened by the cloud plan's row 9.3, decision 0288's amendment of 2026-12-11;
/// the catalog of named kinds and venues, `InventoryOf`, the owner's «yes do» of 2026-12-18; `ScanProperties`, the
/// range twin of the `PropertiesAsOf` it already sends).
#[test]
fn each_role_is_admitted_exactly_as_the_verb_table_says() {
    const OPEN_TO_BACKTESTER: [&str; 31] = [
        "Ping",
        "Status",
        "LoadBars",
        "ScanQuotes",
        "ScanTrades",
        "ScanBookUpdates",
        "ScanDepth",
        "ScanCohort",
        "ScanPerpMetrics",
        "ScanTexts",
        "ScanChain",
        "ScanFinancialFacts",
        "ScanInstitutionalHoldings",
        "ScanTextScores",
        "PropertiesAsOf",
        "ScanProperties",
        "ListSeries",
        "Inventory",
        "InventoryOf",
        "SeriesGaps",
        "SeriesFacts",
        "SeriesDays",
        "TradeOrdinal",
        "Coverage",
        "InstrumentLists",
        "InstrumentListsOfVenues",
        "KeptRowsOfVenues",
        "VenueCatalog",
        "SymbolSets",
        "SetSymbolSet",
        "DeleteSymbolSet",
    ];
    let every = one_of_every_request();
    let kinds: Vec<&str> = every.iter().map(request_kind).collect();
    for kind in OPEN_TO_BACKTESTER {
        assert!(kinds.contains(&kind), "the sample set lacks {kind}");
    }
    for request in &every {
        let (kind, row, needs) =
            (request_kind(request), command_roles(request), required_scope(request));
        for role in ROLES {
            let want = match role {
                Role::Reader => needs == VerbScope::Read,
                Role::Backtester => OPEN_TO_BACKTESTER.contains(&kind),
                Role::Trader | Role::Admin => needs != VerbScope::Trade,
            };
            assert_eq!(role_may(role, row), want, "{role} {kind}");
        }
    }
    let open: std::collections::BTreeSet<&str> = every
        .iter()
        .filter(|r| role_may(Role::Backtester, command_roles(r)))
        .map(request_kind)
        .collect();
    assert_eq!(open.len(), OPEN_TO_BACKTESTER.len());
}

/// **The page's schema offers a `backtester` exactly its verbs** (`ws-schema`, the research-cloud plan's row 10.6): the
/// rendered [`Request`] schema names a verb's tag iff [`command_roles`] opens it to `backtester`, so a closed verb left
/// without its `schemars(skip)` and an open one given one both fail here.
#[cfg(feature = "ws-schema")]
#[test]
fn the_schema_names_exactly_the_verbs_a_backtester_may_send() {
    let schema = schemars::schema_for!(Request).to_value();
    let mut named = std::collections::BTreeSet::new();
    for variant in schema["oneOf"].as_array().expect("an externally tagged enum is a oneOf") {
        // A unit variant is a string (`enum` or `const`), any other a one-key object (`required`).
        let units = variant["enum"].as_array().into_iter().flatten().chain(variant.get("const"));
        let keys = variant["required"].as_array().into_iter().flatten();
        named.extend(units.chain(keys).filter_map(serde_json::Value::as_str).map(str::to_string));
    }
    for request in one_of_every_request() {
        let tag = wire_tag(&request);
        let may = role_may(Role::Backtester, command_roles(&request));
        assert_eq!(named.contains(&tag), may, "{tag}: in the schema, and open to a backtester");
    }
}

/// **What each verb DOES** (`CommandRoles::writes`, what the daemon records in the activity journal: the research-cloud
/// plan's row 11.1): every Write verb (a backfill and its cancel, an import, a fetch, a symbol list, the kept lists, the
/// operator's instruments, a credential relay, a delete) and the two read-side writes that store. Never a read, a
/// subscription, an upload's begin or chunk (they stage the file), the daemons' own channel, nor the operator's
/// instruments asked with nothing to change.
#[test]
fn only_the_verbs_that_change_something_write() {
    const WRITES: [&str; 13] = [
        "Backfill",
        "CancelBackfill",
        "ImportArchive",
        "FetchArchive",
        "SetSymbolSet",
        "DeleteSymbolSet",
        "RefreshInstrumentLists",
        "OperatorInstruments",
        "CredentialsChanged",
        "ImportExecFills",
        "DeleteSeries",
        "SeedSeries",
        "CsvUploadEnd",
    ];
    for r in one_of_every_request() {
        let kind = request_kind(&r);
        assert_eq!(command_roles(&r).writes, WRITES.contains(&kind), "{kind}");
    }
    let read_rows = Request::OperatorInstruments {
        venue: "ig".to_string(),
        add: Vec::new(),
        remove: Vec::new(),
        stated: None,
    };
    assert!(!command_roles(&read_rows).writes, "nothing to add or remove reads the rows");
}
