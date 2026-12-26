//! EOD (end-of-day) daily-OHLCV backfill — a **pluggable multi-source** collector for equity
//! indices / stocks (S&P 500, VIX, Nasdaq, Dow, individual tickers). Fetch daily bars for a
//! configurable symbol from a selectable provider and ingest them as `kind=bar` (interval `1d`)
//! into the `vike-data` `HistoryStore`.
//!
//! These are read-only DATA sources, not execution venues — so they live here in vike-backfill (the
//! historical-backfill crate), NOT under `crates/bridges/` (which is for venues we trade). Nothing
//! depends on live trading of the ingested instruments.
//!
//! The extensibility point is the [`EodSource`] trait: adding a provider is one impl (~30 lines) —
//! build a URL, GET it, hand the body to a PURE parser ([`parse_yahoo_json`], fixture-tested, no
//! network). The single shipped provider is [`yahoo`] (live-verified). A stooq provider was dropped
//! after a live test showed stooq now fronts its CSV endpoint with a JavaScript proof-of-work
//! anti-bot wall that a plain HTTP client can't pass; the trait means future keyless sources (or
//! bring-your-own-key ones like Alpha Vantage / Tiingo) slot in as new files.
//! Design: `docs/superpowers/specs/2026-07-11-eod-backfill-design.md`.

pub mod yahoo;

use vike_marketdata::Bar;
use vike_model::Market;
use vike_store::HistoryStoreDataFusion;

use crate::error::CollectError;
use crate::provider_market::RefusalBackfillProviderMarket;

/// A pluggable end-of-day data provider. One impl per source.
pub trait EodSource {
    /// Provider name — used as the default store `venue` (provenance) and in logs.
    fn name(&self) -> &str;
    /// Daily OHLCV bars for the provider's own `ticker` symbol, most-recent `years` back,
    /// ts-ascending, from `base`: the provider's `venue_url` row (decision 0265), which the bin
    /// reads under the provider's [`EodSource::name`] (`crate::cli::history_base`); the path stays
    /// the provider's. `ticker` is the SOURCE-specific symbol (e.g. yahoo `^GSPC` for the S&P 500);
    /// the bin maps a vike symbol → this ticker.
    fn fetch(&self, base: &str, ticker: &str, years: u32) -> Result<Vec<Bar>, CollectError>;
}

/// Resolve a provider by name. Adding a source = one arm here + one impl file.
pub fn source_by_name(name: &str) -> Option<Box<dyn EodSource>> {
    match name {
        "yahoo" => Some(Box::new(yahoo::YahooSource)),
        _ => None,
    }
}

/// The provider names `source_by_name` accepts (for `--help` / error messages).
pub const SOURCES: &[&str] = &["yahoo"];

/// Blocking GET → body string. Yahoo 403s a request with no `User-Agent`; the collector agent sends
/// `vike_transport::http::USER_AGENT` on every GET.
/// Non-2xx or a read failure → [`CollectError::Fetch`]. Delegates to the shared
/// [`crate::http::get_to_string`] — which uses an `http_status_as_error(false)` agent, so unlike the
/// old plain `ureq::agent()` the non-2xx body head is actually surfaced (finding F21 drift fix).
pub(crate) fn http_get(url: &str) -> Result<String, CollectError> {
    crate::http::get_to_string(url, &crate::http::GetOptions::default(), "eod")
}

/// Parse a Yahoo `v8/finance/chart` JSON body: `chart.result[0].timestamp[]` (epoch SECONDS) +
/// `indicators.quote[0].{open,high,low,close,volume}[]`. An index with any `null` OHLC field is
/// skipped (Yahoo emits nulls for no-trade days). `CollectError::Fetch` on a shape mismatch / empty.
pub fn parse_yahoo_json(v: &serde_json::Value) -> Result<Vec<Bar>, CollectError> {
    let result = v
        .get("chart")
        .and_then(|c| c.get("result"))
        .and_then(|r| r.get(0))
        .ok_or_else(|| CollectError::Fetch("yahoo: missing chart.result[0]".into()))?;
    let ts = result
        .get("timestamp")
        .and_then(|t| t.as_array())
        .ok_or_else(|| CollectError::Fetch("yahoo: missing timestamp[]".into()))?;
    let quote = result
        .get("indicators")
        .and_then(|i| i.get("quote"))
        .and_then(|q| q.get(0))
        .ok_or_else(|| CollectError::Fetch("yahoo: missing indicators.quote[0]".into()))?;
    let col = |name: &str| quote.get(name).and_then(|a| a.as_array());
    let (open, high, low, close, volume) =
        match (col("open"), col("high"), col("low"), col("close"), col("volume")) {
            (Some(o), Some(h), Some(l), Some(c), Some(v)) => (o, h, l, c, v),
            _ => return Err(CollectError::Fetch("yahoo: missing OHLCV arrays".into())),
        };
    let mut out = Vec::with_capacity(ts.len());
    for (i, tsv) in ts.iter().enumerate() {
        let (Some(t), Some(o), Some(h), Some(l), Some(c)) = (
            tsv.as_i64(),
            open.get(i).and_then(|x| x.as_f64()),
            high.get(i).and_then(|x| x.as_f64()),
            low.get(i).and_then(|x| x.as_f64()),
            close.get(i).and_then(|x| x.as_f64()),
        ) else {
            continue; // null OHLC (no-trade day) or short array → skip this index
        };
        let vol = volume.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
        out.push(Bar {
            // Yahoo's `t` is market-open epoch-SECONDS, not UTC midnight — floor to UTC-midnight
            // like every other `1d`-interval consolidator so `vike_marketdata::resample`'s
            // weekly rollup (which buckets by day) doesn't misalign against an intraday-open ts.
            timestamp: vike_model::time::floor_ms_to_utc_day(t * 1000),
            open: o,
            high: h,
            low: l,
            close: c,
            volume: vol,
            symbol: None,
        });
    }
    if out.is_empty() {
        return Err(CollectError::Fetch("yahoo: no usable bars".into()));
    }
    out.sort_by_key(|b| b.timestamp);
    Ok(out)
}

/// Yahoo's `meta.exchangeName` words and the ISO 10383 MIC each one is (the owner's provider + market ruling of
/// 2026-11-28): CLOSED, so a chart of an exchange it does not read is refused unless the request names the market.
/// An INDEX (`instrumentType`) is computed, not traded, and has no market whatever its `exchangeName` says.
pub const YAHOO_EXCHANGES: [(&str, &str); 26] = [
    ("NMS", "XNAS"),
    ("NGM", "XNAS"),
    ("NCM", "XNAS"),
    ("NYQ", "XNYS"),
    ("ASE", "XASE"),
    ("PCX", "ARCX"),
    ("BTS", "BATS"),
    ("LSE", "XLON"),
    ("GER", "XETR"),
    ("PAR", "XPAR"),
    ("AMS", "XAMS"),
    ("MIL", "XMIL"),
    ("MCE", "XMAD"),
    ("STO", "XSTO"),
    ("EBS", "XSWX"),
    ("NSI", "XNSE"),
    ("BSE", "XBOM"),
    ("JPX", "XTKS"),
    ("HKG", "XHKG"),
    ("SHH", "XSHG"),
    ("SHZ", "XSHE"),
    ("KSC", "XKRX"),
    ("TAI", "XTAI"),
    ("ASX", "XASX"),
    ("TOR", "XTSE"),
    ("SAO", "BVMF"),
];

/// What a yahoo chart says of its instrument beside the bars: `chart.result[0].meta`'s `exchangeName` and
/// `instrumentType` (each `None` when absent).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct YahooMeta {
    pub exchange_name: Option<String>,
    pub instrument_type: Option<String>,
}

/// [`YahooMeta`] of a v8 chart body.
pub fn parse_yahoo_meta(v: &serde_json::Value) -> YahooMeta {
    let meta = v.pointer("/chart/result/0/meta");
    let word = |name: &str| {
        meta.and_then(|m| m.get(name)).and_then(serde_json::Value::as_str).map(str::to_string)
    };
    YahooMeta { exchange_name: word("exchangeName"), instrument_type: word("instrumentType") }
}

/// The market a yahoo series of `ticker` is kept under: `market` when the request names one (a MIC of
/// [`YAHOO_EXCHANGES`]), else none for an INDEX, else the MIC its `exchangeName` is.
///
/// # Errors
/// [`RefusalBackfillProviderMarket::YahooMarketUnknown`] for a named market outside the table,
/// [`RefusalBackfillProviderMarket::YahooExchangeUnknown`] for an `exchangeName` the table does not read.
pub fn yahoo_market(
    meta: &YahooMeta,
    ticker: &str,
    market: Option<&str>,
) -> Result<Option<Market>, CollectError> {
    let mic_of = |word: &str| {
        YAHOO_EXCHANGES
            .iter()
            .find(|(_, mic)| *mic == word)
            .and_then(|(_, mic)| Market::from_word(mic))
    };
    if let Some(word) = market {
        let mut known: Vec<&str> = YAHOO_EXCHANGES.iter().map(|(_, mic)| *mic).collect();
        known.dedup();
        return mic_of(word).map(Some).ok_or_else(|| {
            let refusal = RefusalBackfillProviderMarket::YahooMarketUnknown {
                market: word.to_string(),
                known: known.join(", "),
            };
            CollectError::Refused(refusal.carried())
        });
    }
    if meta.instrument_type.as_deref() == Some("INDEX") {
        return Ok(None);
    }
    let name = meta.exchange_name.as_deref().unwrap_or_default();
    let row = YAHOO_EXCHANGES.iter().find(|(yahoo, _)| *yahoo == name);
    row.and_then(|(_, mic)| Market::from_word(mic)).map(Some).ok_or_else(|| {
        let refusal = RefusalBackfillProviderMarket::YahooExchangeUnknown {
            exchange_name: name.to_string(),
            ticker: ticker.to_string(),
            known: YAHOO_EXCHANGES.map(|(yahoo, _)| yahoo).join(", "),
        };
        CollectError::Refused(refusal.carried())
    })
}

/// **A yahoo backfill of `symbol`'s daily bars over `[start_ms, end_ms]`**, the vendor half the datahub's vendor
/// row runs: one chart of the window (`yahoo::fetch_window`, at `base`), its market read off the answer
/// ([`yahoo_market`], `market` overriding), then the kline ingest into that market's leaf (`venue=yahoo/market=…`,
/// or no `market=` for an index): its forming-bar guard and its window key (`yahoo:{symbol}:1d:{start}-{end}`).
/// Returns bars written.
///
/// # Errors
/// [`RefusalBackfillProviderMarket::VendorIntervalUnknown`] for an interval other than `1d`, the fetch's, [`yahoo_market`]'s,
/// the ingest's.
pub fn backfill_yahoo(
    store: &HistoryStoreDataFusion,
    base: &str,
    (market, symbol, interval): (Option<&str>, &str, &str),
    (start_ms, end_ms): (i64, i64),
) -> Result<usize, CollectError> {
    if interval != "1d" {
        let refusal = RefusalBackfillProviderMarket::VendorIntervalUnknown {
            vendor: "yahoo".to_string(),
            interval: interval.to_string(),
            known: "`1d`".to_string(),
        };
        return Err(CollectError::Refused(refusal.carried()));
    }
    let chart = yahoo::fetch_window(base, symbol, start_ms, end_ms)?;
    let bars = parse_yahoo_json(&chart)?;
    let handle =
        yahoo_market(&parse_yahoo_meta(&chart), symbol, market)?.map(|m| store.in_market(m));
    let venue = vike_model::DataProvider::Yahoo.word();
    crate::klines::ingest_klines(
        handle.as_ref().unwrap_or(store),
        venue,
        symbol,
        "1d",
        start_ms,
        end_ms,
        |_, _, _, _| Ok(bars),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_yahoo_json_seconds_to_ms_and_null_skip() {
        let v: serde_json::Value = serde_json::from_str(
            r#"{"chart":{"result":[{
                "timestamp":[1577836800,1577923200,1578009600],
                "indicators":{"quote":[{
                    "open":[100.0,null,102.0],
                    "high":[101.0,null,103.0],
                    "low":[99.0,null,101.5],
                    "close":[100.5,null,102.5],
                    "volume":[1000,null,1200]
                }]}
            }]}}"#,
        )
        .unwrap();
        let bars = parse_yahoo_json(&v).unwrap();
        assert_eq!(bars.len(), 2, "the null middle row is skipped");
        assert_eq!(bars[0].timestamp, 1_577_836_800_000, "seconds → ms");
        assert!((bars[0].open - 100.0).abs() < 1e-9);
        assert_eq!(bars[1].timestamp, 1_578_009_600_000);
        assert!((bars[1].close - 102.5).abs() < 1e-9);
        // ts-ascending
        assert!(bars.windows(2).all(|w| w[0].timestamp <= w[1].timestamp));
    }

    #[test]
    fn parse_yahoo_json_floors_market_open_timestamp_to_utc_midnight() {
        // Yahoo's real `t` is market-open epoch-seconds (NYSE ~14:30 UTC), NOT midnight — unlike
        // the sibling test above whose fixture timestamps happen to already be midnight-aligned.
        // 1_700_000_400 = 2023-11-14 21:00:00 UTC (an arbitrary non-midnight instant); its UTC day
        // starts at 1_699_920_000.
        let market_open_s = 1_700_000_400_i64;
        let day_start_ms = 1_699_920_000_000_i64;
        assert_eq!(
            vike_model::time::epoch_ms_to_utc_date(market_open_s * 1000),
            vike_model::time::epoch_ms_to_utc_date(day_start_ms),
            "test fixture sanity: same calendar day"
        );
        let v: serde_json::Value = serde_json::from_str(&format!(
            r#"{{"chart":{{"result":[{{
                "timestamp":[{market_open_s}],
                "indicators":{{"quote":[{{
                    "open":[100.0],"high":[101.0],"low":[99.0],"close":[100.5],"volume":[1000]
                }}]}}
            }}]}}}}"#
        ))
        .unwrap();
        let bars = parse_yahoo_json(&v).unwrap();
        assert_eq!(bars.len(), 1);
        assert_eq!(
            bars[0].timestamp, day_start_ms,
            "stored ts is UTC-midnight-floored, not market-open"
        );
    }

    #[test]
    fn parse_yahoo_json_bad_shape_is_error() {
        let v: serde_json::Value = serde_json::from_str(r#"{"chart":{"result":[]}}"#).unwrap();
        assert!(parse_yahoo_json(&v).is_err());
        let v2: serde_json::Value =
            serde_json::from_str(r#"{"chart":{"result":[{"timestamp":[]}]}}"#).unwrap();
        assert!(parse_yahoo_json(&v2).is_err(), "no quote arrays → error");
    }

    /// A chart's `exchangeName` is read into its MIC, an index has no market, a named market overrides both,
    /// and a word either table does not read is refused, typed.
    #[test]
    fn a_charts_exchange_is_read_into_its_market() {
        let chart = |name: &str, kind: &str| -> YahooMeta {
            let v: serde_json::Value = serde_json::from_str(&format!(
                r#"{{"chart":{{"result":[{{"meta":{{"exchangeName":"{name}","instrumentType":"{kind}"}}}}]}}}}"#
            ))
            .unwrap();
            parse_yahoo_meta(&v)
        };
        let xnas = Market::from_word("XNAS");
        assert_eq!(yahoo_market(&chart("NMS", "EQUITY"), "AAPL", None).unwrap(), xnas);
        assert_eq!(
            yahoo_market(&chart("NYQ", "ETF"), "SPY", None).unwrap(),
            Market::from_word("XNYS")
        );
        assert_eq!(yahoo_market(&chart("SNP", "INDEX"), "^GSPC", None).unwrap(), None, "an index");
        assert_eq!(yahoo_market(&chart("ZZZ", "EQUITY"), "X", Some("XNAS")).unwrap(), xnas);
        let refused = |meta: &YahooMeta, market: Option<&str>| match yahoo_market(meta, "X", market)
        {
            Err(CollectError::Refused(why)) => why.rendered(),
            other => panic!("{other:?}"),
        };
        assert!(refused(&chart("ZZZ", "EQUITY"), None).contains("backfill.yahoo.exchange.unknown"));
        assert!(
            refused(&chart("NMS", "EQUITY"), Some("XXXX"))
                .contains("backfill.yahoo.market.unknown")
        );
        assert_eq!(parse_yahoo_meta(&serde_json::json!({})), YahooMeta::default());
        for (_, mic) in YAHOO_EXCHANGES {
            assert!(Market::from_word(mic).is_some(), "{mic} is a MIC");
        }
    }

    #[test]
    fn source_registry() {
        assert!(source_by_name("yahoo").is_some());
        assert!(source_by_name("stooq").is_none(), "stooq was dropped (anti-bot wall)");
        assert_eq!(SOURCES, &["yahoo"]);
    }
}
