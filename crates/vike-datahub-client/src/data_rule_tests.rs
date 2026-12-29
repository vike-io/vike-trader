//! Which role reads under the box's rule, and what each verb of the plane is judged as.

use super::*;
use vike_data::SeriesId;
use vike_model::{RefusalDataRuleId, Venue};

/// The research cloud's row, as an example: every account kind, and three providers.
fn cloud() -> DataRule {
    DataRule::parse(
        "exec_fill,exec_order,exec_forecast,exec_funding,equity,databento,tardis,alpaca",
    )
    .expect("the row reads")
}

/// A request from its JSON frame: the wire's own shape, so a test names only the fields it means.
fn request(frame: serde_json::Value) -> Request {
    serde_json::from_value(frame).expect("a request frame")
}

fn refused_as(rule: &DataRule, frame: serde_json::Value) -> Option<RefusalDataRuleId> {
    judge(rule, &request(frame)).err().map(|refusal| refusal.id())
}

/// Only a `backtester` takes the box's rule; the owner's roles, a shared key and a key-less hub read everything.
#[test]
fn only_a_backtester_takes_the_boxs_rule() {
    let rule = cloud();
    assert_eq!(connection_rule(Some(Role::Backtester), &rule), rule);
    for role in [Some(Role::Reader), Some(Role::Trader), Some(Role::Admin), None] {
        assert!(connection_rule(role, &rule).is_open(), "{role:?}");
    }
}

/// The account's own rows are refused by the rule itself, whatever the command table says of the verb (the
/// plan's (ы): `ScanExecFills`, `ScanExecOrders`, `ScanEquity`, `ExecutionAccountPositions`, and the rest it names).
#[test]
fn every_account_read_is_refused_under_the_cloud_rule() {
    let rule = cloud();
    let span = |venue: &str| serde_json::json!({ "venue": venue, "symbol": "BTCUSDT", "start": null, "end": null });
    for verb in ["ScanExecFills", "ScanExecOrders", "ScanEquity", "ScanForecasts"] {
        assert_eq!(
            refused_as(&rule, serde_json::json!({ verb: span("binance") })),
            Some(RefusalDataRuleId::KindClosed),
            "{verb}"
        );
    }
    for frame in [
        serde_json::json!({ "ExecutionAccountPositions": { "at_or_before_ms": 0 } }),
        serde_json::json!("ExecutionStreams"),
        serde_json::json!({ "GatewayLinks": { "since_ms": 0 } }),
        serde_json::json!({ "ExecutionSeries": { "venue": null, "symbol": null, "start": null, "end": null } }),
        serde_json::json!({ "ImportExecFills": { "venue": "binance", "symbol": "BTCUSDT", "export": "" } }),
    ] {
        assert_eq!(
            refused_as(&rule, frame.clone()),
            Some(RefusalDataRuleId::KindClosed),
            "{frame}"
        );
    }
    let facts = Request::SeriesFacts {
        id: SeriesId::per_symbol(
            StoreKindId::ExecFill,
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            None,
        ),
    };
    assert!(judge(&rule, &facts).is_err(), "a series' facts are its kind's");
}

/// A closed provider's bars and ticks are refused, its market's too; an open provider's bars are read.
#[test]
fn a_closed_providers_reads_are_refused_and_an_open_ones_are_not() {
    let rule = cloud();
    let bars = |venue: &str| {
        serde_json::json!({ "LoadBars": {
            "venue": venue, "symbol": "AAPL", "interval": "1d", "start": null, "end": null
        } })
    };
    assert_eq!(refused_as(&rule, bars("alpaca")), Some(RefusalDataRuleId::ProviderClosed));
    let refusal = judge(&rule, &request(bars("alpaca"))).unwrap_err();
    assert!(
        refusal.rendered().contains("data.rule.provider_closed")
            && refusal.to_string().contains("alpaca")
    );
    let market_trades = serde_json::json!({ "ScanTrades": {
        "venue": "tardis", "symbol": "BTCUSDT", "start": null, "end": null, "market": "binance"
    } });
    assert_eq!(refused_as(&rule, market_trades), Some(RefusalDataRuleId::ProviderClosed));
    let days = serde_json::json!({ "SeriesDays": {
        "venue": "databento", "symbol": "ES", "interval": "1m", "start": null, "end": null
    } });
    assert_eq!(refused_as(&rule, days), Some(RefusalDataRuleId::ProviderClosed));
    assert_eq!(refused_as(&rule, bars("binance")), None);
    assert_eq!(
        refused_as(&rule, serde_json::json!("ListSeries")),
        None,
        "the catalog is rows 9.3 and 9.4's"
    );
}

/// No row closes nothing: the open rule admits every verb above.
#[test]
fn the_open_rule_admits_every_read() {
    let open = DataRule::default();
    let fills = serde_json::json!({ "ScanExecFills": {
        "venue": "binance", "symbol": "BTCUSDT", "start": null, "end": null
    } });
    assert_eq!(refused_as(&open, fills), None);
    assert_eq!(refused_as(&open, serde_json::json!("ExecutionStreams")), None);
}

/// **A listing leaves out what the rule closes, by the read's own decision**: a closed provider's series, a closed
/// kind's series, a closed venue's instrument list (and its catalog, refused when named), a closed provider's
/// coverage row (a closed kind's days blanked in an open one's); the open rule lists everything.
#[test]
fn a_listing_leaves_out_what_the_rule_closes() {
    use std::collections::BTreeMap;

    use vike_data::{InstrumentCoverage, InstrumentCoverageKey, InstrumentCoverageKindDays};

    let rule = cloud();
    let (alpaca, binance) =
        (SeriesOrigin::venue(Venue::Alpaca), SeriesOrigin::venue(Venue::Binance));
    let bars = |venue| SeriesId::per_symbol(StoreKindId::Bar, venue, "AAPL", None);
    let fills = SeriesId::per_symbol(StoreKindId::ExecFill, binance, "BTCUSDT", None);
    assert!(lists(&rule, &bars(binance)));
    assert!(!lists(&rule, &bars(alpaca)), "a closed provider's series");
    assert!(!lists(&rule, &fills), "a closed kind's series");
    assert!(lists_venue(&rule, "binance") && !lists_venue(&rule, "alpaca"));
    let catalog = |venue: &str| serde_json::json!({ "VenueCatalog": { "venue": venue } });
    assert_eq!(refused_as(&rule, catalog("alpaca")), Some(RefusalDataRuleId::ProviderClosed));
    assert_eq!(refused_as(&rule, catalog("binance")), None);

    let days = InstrumentCoverageKindDays { present: vec![1, 2], gaps: Vec::new() };
    let row = |venue| InstrumentCoverage {
        key: InstrumentCoverageKey { venue, label: "AAPL".into(), grouped: false },
        kinds: BTreeMap::from([
            (StoreKindId::Trade, days.clone()),
            (StoreKindId::Book, days.clone()),
        ]),
    };
    let report = vec![row(alpaca), row(binance)];
    let listed = coverage_listed(&rule, report.clone());
    assert_eq!(listed, vec![row(binance)], "the closed provider's row is left out");
    let no_books = coverage_listed(&DataRule::parse("book").expect("reads"), report.clone());
    assert!(no_books.iter().all(|r| r.kinds[&StoreKindId::Book].absent() && !r.kinds[&StoreKindId::Trade].absent()));

    let open = DataRule::default();
    assert!(lists(&open, &bars(alpaca)) && lists(&open, &fills) && lists_venue(&open, "alpaca"));
    assert_eq!(coverage_listed(&open, report.clone()), report);
}
