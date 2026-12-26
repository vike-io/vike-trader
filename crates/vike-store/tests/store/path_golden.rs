//! **A fixed write set leaves the leaves `origin/main` ec1491a2be left** (the typed data seam's T13a): the
//! text verbs write one series of each shape (a provider's bars at three intervals, the funding label, a user
//! lane, the user venue, a venue's quotes and trades, a grouped family, a provider's market, a feed's texts),
//! and the store's directories are compared with the list `origin/main` wrote, leaf for leaf.
//!
//! The read back closes the loop: every series `list_series` names has rows by `series_coverage`, which
//! addresses its leaf from the id alone (`series_dir_of`), so an id whose venue or interval read back in
//! another word would name an empty leaf here. Only verbs `origin/main` has too, so the same file runs there.
//!
//! The account and fundamental verbs (T13c: equity, fills, orders, forecasts, SEC facts and holdings) take a typed
//! origin, so their set is a second test this file's `origin/main` cannot run; its leaves are the ones `ticks_dir`
//! spells for those words there.

use std::path::Path;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::DataProvider;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_data::test_support::grouped_ticks::trade;
use vike_data::{
    ExecFillRow, ExecForecastRow, ExecOrderRow, FinancialFactRow, HistoryStore,
    InstitutionalHoldingRow, TextRow,
};
use vike_model::{EquitySample, Feed, Market};
use vike_store::HistoryStoreDataFusion;

use crate::common::{DAY, bar, qt, tt};

/// Every leaf (the directory holding a `_manifest.json`) [`write`] leaves, as `origin/main` ec1491a2be left them.
const GOLDEN: &[&str] = &[
    "kind=bar/venue=binance/source=user-hourly/symbol=BTCUSDT/interval=1h",
    "kind=bar/venue=binance/symbol=BTCUSDT/interval=15m",
    "kind=bar/venue=binance/symbol=BTCUSDT/interval=1h",
    "kind=bar/venue=bybit/symbol=BTCUSDT.P/interval=funding",
    "kind=bar/venue=okx/symbol=BTC-USDT/interval=1d",
    "kind=bar/venue=user/symbol=MYINDEX/interval=1d",
    "kind=quote/venue=dukascopy/symbol=EURUSD",
    "kind=text/venue=news/symbol=rss",
    "kind=trade/venue=hyperliquid/symbol=BTC",
    "kind=trade/venue=polymarket/group=btc-updown-5m",
    "kind=trade/venue=tardis/market=binance/symbol=BTCUSDT",
];

/// One series of each shape, each under its own commit key.
fn write(store: &HistoryStoreDataFusion) {
    let one = |close| [bar(DAY, close)];
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &one(100.0),
            Some("bars-1h"),
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 15, unit: TimeUnit::Minute },
            &one(100.0),
            Some("bars-15m"),
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Okx),
            "BTC-USDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &one(100.0),
            Some("bars-1d"),
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::User),
            "MYINDEX",
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &one(7.0),
            Some("user-bars"),
        )
        .unwrap();
    let rate = [bar(DAY, 0.0)];
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT.P",
            BarInterval::Funding,
            &rate,
            Some("funding"),
        )
        .unwrap();
    let lane = one(101.0);
    store
        .append_bars_sourced("binance", "user-hourly", "BTCUSDT", "1h", &lane, Some("lane"))
        .unwrap();
    store
        .append_quotes(
            SeriesOrigin::venue(Venue::Dukascopy),
            "EURUSD",
            &[qt(DAY, 1.1)],
            Some("quotes"),
        )
        .unwrap();
    store
        .append_trades(
            SeriesOrigin::venue(Venue::Hyperliquid),
            "BTC",
            &[tt(DAY, 100.0, 1.0)],
            Some("trades"),
        )
        .unwrap();
    let family = [trade("BTC-UP", DAY, 1), trade("BTC-DOWN", DAY + 1, 2)];
    store.append_trades_grouped("polymarket", "btc-updown-5m", &family, Some("grouped")).unwrap();
    let market = Market::from_word("binance").expect("a market");
    let tardis = store.in_market(market);
    tardis
        .append_trades(
            SeriesOrigin::Data(DataProvider::Tardis),
            "BTCUSDT",
            &[tt(DAY, 100.0, 1.0)],
            Some("market"),
        )
        .unwrap();
    let text = TextRow {
        url: "https://example.com/a".to_string(),
        ..TextRow::new(Feed::News, "rss", DAY)
    };
    store.append_texts(Feed::News, "rss", &[text], Some("texts")).unwrap();
}

/// Every directory under `root` holding a `_manifest.json`, relative and `/`-joined, sorted.
fn leaves(root: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if path.file_name().is_some_and(|n| n == "_manifest.json") {
                let leaf = path.parent().unwrap().strip_prefix(root).unwrap();
                let parts: Vec<String> = leaf
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                out.push(parts.join("/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

/// Every leaf [`write_account`] leaves (T13c): the leaves `origin/main` 90c1374627's text verbs spell for the same
/// words, `ticks_dir` being untouched and each origin's word the text it replaces.
const ACCOUNT_GOLDEN: &[&str] = &[
    "kind=equity/venue=user/symbol=TOTAL",
    "kind=exec_fill/venue=binance/symbol=BTCUSDT",
    "kind=exec_forecast/venue=binance/symbol=BTCUSDT",
    "kind=exec_order/venue=binance/symbol=BTCUSDT",
    "kind=financial_fact/venue=sec/symbol=0000320193",
    "kind=institutional_holding/venue=sec/symbol=0001067983",
];

/// One series of each account and fundamental kind, through the verbs that take a typed origin since T13c.
fn write_account(store: &HistoryStoreDataFusion) {
    let binance = SeriesOrigin::venue(Venue::Binance);
    let sec = SeriesOrigin::Data(DataProvider::Sec);
    let equity = EquitySample {
        timestamp: DAY,
        venue: vike_model::EquitySeries::Total,
        equity: 1.0,
        realized: 0.0,
        unrealized: 0.0,
        missing_prices: 0,
    };
    store.append_equity(SeriesOrigin::venue(Venue::User), "TOTAL", &[equity], Some("eq")).unwrap();
    let fill = ExecFillRow {
        ts: DAY,
        trade_id: "t1".into(),
        order_client_id: "c1".into(),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        px: 100.0,
        commission: 0.0,
        mark_price: None,
        liquidity_side: String::new(),
        commission_asset: String::new(),
        venue_order_id: None,
        account: None,
        position_side: None,
        corrects_trade_id: None,
        correction_seq: None,
        mount_id: None,
        received_ms: None,
        ownership: None,
        journal_sequence: None,
        journal_generation: None,
        quote_currency: None,
        account_per_quote: None,
    };
    store.append_exec_fills(binance, "BTCUSDT", &[fill], Some("fills")).unwrap();
    let order = ExecOrderRow {
        ts: DAY,
        order_client_id: "c1".into(),
        venue: "binance".into(),
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: "LIMIT".into(),
        status: "FILLED".into(),
        price: Some(100.0),
        trigger_price: None,
        venue_order_id: None,
        filled_qty: 1.0,
        avg_fill_px: 100.0,
        account: None,
        mount_id: None,
        ownership: None,
        journal_sequence: None,
        journal_generation: None,
        reason: None,
        cancel_cause: None,
        error: None,
    };
    store.append_exec_orders(binance, "BTCUSDT", &[order], Some("orders")).unwrap();
    let forecast = ExecForecastRow {
        ts: DAY,
        mount_id: "m".into(),
        value: 1.0,
        horizon_ms: 1,
        confidence: None,
    };
    store.append_forecasts(binance, "BTCUSDT", &[forecast], Some("forecasts")).unwrap();
    let fact = FinancialFactRow {
        filed_ms: DAY,
        cik: "0000320193".into(),
        entity: String::new(),
        taxonomy: "us-gaap".into(),
        concept: "Assets".into(),
        unit: "USD".into(),
        period_start: String::new(),
        period_end: "2026-09-30".into(),
        value: 1.0,
        accession: "a1".into(),
        fiscal_year: String::new(),
        fiscal_period: String::new(),
        form: "10-K".into(),
        frame: String::new(),
    };
    store.append_financial_facts(sec, "0000320193", &[fact], Some("facts")).unwrap();
    let holding = InstitutionalHoldingRow {
        filed_ms: DAY,
        accession: "a2".into(),
        filer_cik: "0001067983".into(),
        filer_name: String::new(),
        period: "2026-09-30".into(),
        submission_type: "13F-HR".into(),
        amendment_type: String::new(),
        issuer: String::new(),
        class_title: String::new(),
        cusip: "037833100".into(),
        value_usd: 1,
        shares: 1,
        shares_type: "SH".into(),
        put_call: String::new(),
    };
    store.append_institutional_holdings(sec, "0001067983", &[holding], Some("holdings")).unwrap();
}

#[test]
fn the_account_and_fundamental_verbs_leave_the_leaves_main_spells() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    write_account(&store);
    assert_eq!(leaves(dir.path()), ACCOUNT_GOLDEN, "the store's leaves moved");
}

#[test]
fn a_fixed_write_set_leaves_the_leaves_main_left() {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    write(&store);
    assert_eq!(leaves(dir.path()), GOLDEN, "the store's leaves moved");

    let listed = store.list_series().unwrap();
    assert_eq!(listed.len(), GOLDEN.len(), "one listed series per leaf: {listed:?}");
    for id in &listed {
        let coverage = store.series_coverage(id).unwrap();
        assert!(
            coverage.rows > 0,
            "{id:?} names a leaf with no rows: its words read back in another spelling"
        );
    }
}
