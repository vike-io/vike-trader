//! **A COIN-M contract's live streams, over frames RECORDED from Binance's public COIN-M socket**
//! (`wss://dstream.binance.com`, `btcusd_perp` and `btcusd_261225`, 2026-11-08; public market data, no
//! account).
//!
//! Each test subscribes a session client of the one market-data engine (decision 0333) against a loopback venue that
//! wears the COIN-M table (`vike_binance::feed::BinanceTables::urls_for` of a COIN-M name over the release's seed, only
//! the host replaced: `super::engine_loopback`), pushes the recorded frames on the streams each dial names, and reads
//! what reached the sink and which path the stream dialled. What the streams do with a COIN-M frame that they do not do
//! with a USDⓈ-M one:
//!
//! - the kline stream reads the bar's volume from `q` (the base asset), because `v` on this book is a CONTRACT count
//!   (`kline_volume` names the column);
//! - the mark stream is the family's, and the frame states the funding rate the datahub keeps;
//! - the trade stream is `@trade` (the raw lane, one row per single fill, as on every Binance book), which streams on
//!   `dstream`.

use vike_binance::family::UrlTable;
use vike_binance::family::feed::decode_kline_frame;
use vike_binance::family::history::klines::VolumeColumn;
use vike_binance::feed::{BinanceTables, kline_volume};
use vike_data::{DataClient, SinkCall};
use vike_marketdata::Symbol;
use vike_marketdata::interval::BarInterval;
use vike_venues::venue_urls::VenueUrls;

use super::engine_loopback::{client, targets, until, venue};

/// `btcusd_perp@kline_1m`, the forming frame and then the CLOSED one of the same minute (spaces as sent).
const KLINES: &[(&str, &str)] = &[
    (
        "btcusd_perp@kline_1m",
        r#"{"e":"kline","E":1794160198677,"s":"BTCUSD_PERP","k":{"t":1794160140000, "T":1794160199999, "s":"BTCUSD_PERP", "i":"1m", "f":1163308136, "L":1163308152, "o":"75640.0", "c":"75640.0", "h":"75640.0", "l":"75639.9", "v":"865", "n":17, "x":false, "q":"1.14357557", "V":"439", "Q":"0.58038075", "B":"0"}}"#,
    ),
    (
        "btcusd_perp@kline_1m",
        r#"{"e":"kline","E":1794160203001,"s":"BTCUSD_PERP","k":{"t":1794160140000, "T":1794160199999, "s":"BTCUSD_PERP", "i":"1m", "f":1163308136, "L":1163308152, "o":"75640.0", "c":"75640.0", "h":"75640.0", "l":"75639.9", "v":"865", "n":17, "x":true, "q":"1.14357557", "V":"439", "Q":"0.58038075", "B":"0"}}"#,
    ),
];
/// `btcusd_perp@markPrice@1s`: the mark, and the funding rate with its next settlement.
const PERP_MARK: &[(&str, &str)] = &[(
    "btcusd_perp@markPrice@1s",
    r#"{"e":"markPriceUpdate","E":1794160197000,"s":"BTCUSD_PERP","p":"75639.90000000","ap":"75639.90000000","P":"75629.40441605","i":"75679.50824586","r":"0.00003710","T":1794182400000,"st":2}"#,
)];
/// `btcusd_261225@markPrice@1s`: a quarterly states `r` 0 and `T` 0, so a mark and no funding.
const QUARTERLY_MARK: &[(&str, &str)] = &[(
    "btcusd_261225@markPrice@1s",
    r#"{"e":"markPriceUpdate","E":1794160197000,"s":"BTCUSD_261225","p":"76233.34704826","ap":"76233.34704826","P":"75629.43226399","i":"75679.55855982","r":"0.00000000","T":0,"st":2}"#,
)];
/// `btcusd_perp@trade`, two consecutive single fills (`q` in contracts). The first is the recorded
/// `@trade` frame (`crates/bridges/binance/src/feed/tick/mod.rs`'s tests); the second is its recorded
/// `@aggTrade` neighbour (`a` 502730033, first and last fill both 1163308153: ONE fill) in the `@trade`
/// spelling.
const TRADES: &[(&str, &str)] = &[
    (
        "btcusd_perp@trade",
        r#"{"e":"trade","E":1794160198677,"T":1794160198676,"s":"BTCUSD_PERP","t":1163308152,"p":"75640.0","q":"18","X":"MARKET","m":false,"st":2}"#,
    ),
    (
        "btcusd_perp@trade",
        r#"{"e":"trade","E":1794160206102,"T":1794160205952,"s":"BTCUSD_PERP","t":1163308153,"p":"75639.9","q":"2","X":"MARKET","m":true,"st":2}"#,
    ),
];

/// The COIN-M table of `symbol` with its futures stream host on the loopback (and its REST origin on a
/// port that refuses, so a warm-up fails at once and the lane goes on with what the socket brought).
fn coin_m_on(symbol: &str, host: &'static str) -> UrlTable {
    // Port 1: nothing listens, and no test's listener can be handed it (a released ephemeral port can be).
    let rest = "http://127.0.0.1:1";
    let tables = BinanceTables::from_urls(&VenueUrls::seed("binance")).expect("the seed's rows");
    UrlTable { perp_websocket: host, perp_rest: rest, ..tables.urls_for(symbol) }
}

fn one_minute() -> BarInterval {
    BarInterval::from_word("1m").expect("1m")
}

/// **The COIN-M kline lane dials `dstream`'s market path and its bars carry the BASE-asset volume**, the
/// unit of the history path (`VolumeColumn::Index7`): `q` 1.14357557 BTC, where `v` says 865 contracts
/// (865 x 100 USD at 75,640). The column is the one production picks for the symbol (`kline_volume`);
/// the `v` column every other book keeps would book 865.
#[test]
fn the_coin_m_kline_lane_books_the_base_asset_volume() {
    let volume = kline_volume("BTCUSD_PERP.P");
    assert_eq!(volume, VolumeColumn::Index7);
    for usd_m_or_spot in ["BTCUSDT.P", "BTCUSDT_261225.P", "BTCUSDT", "BTCUSD_PERP"] {
        assert_eq!(kline_volume(usd_m_or_spot), VolumeColumn::Index5, "{usd_m_or_spot}");
    }
    let v = decode_kline_frame(KLINES[1].1, VolumeColumn::Index5).unwrap().expect("a kline");
    assert_eq!(v.bar.volume, 865.0);
    let q = decode_kline_frame(KLINES[1].1, volume).unwrap().expect("a kline");
    assert_eq!((q.bar.volume, q.closed), (1.14357557, true));

    let (host, dialled) = venue(KLINES);
    let (mut feeds, sink) = client(coin_m_on("BTCUSD_PERP.P", host));
    feeds.subscribe_bars(Symbol::new("BTCUSD_PERP.P"), one_minute()).expect("held");
    let calls = until(&sink, |calls| calls.iter().any(|c| matches!(c, SinkCall::CloseBar { .. })));
    assert!(targets(&dialled).contains(&"/market/stream?streams=btcusd_perp@kline_1m".to_string()));
    let bars: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            SinkCall::FormingBar { symbol, interval, bar, .. } => {
                Some((false, symbol, interval, bar))
            }
            SinkCall::CloseBar { symbol, interval, bar, .. } => Some((true, symbol, interval, bar)),
            _ => None,
        })
        .collect();
    assert_eq!(bars.len(), 2, "{calls:?}");
    for (closed, symbol, interval, bar) in &bars {
        assert_eq!((symbol.as_str(), interval.as_str()), ("BTCUSD_PERP.P", "1m"));
        assert_eq!(
            (bar.timestamp, bar.open, bar.high, bar.low, bar.close),
            (1794160140000, 75640.0, 75640.0, 75639.9, 75640.0)
        );
        assert_eq!(
            bar.volume.to_bits(),
            1.14357557_f64.to_bits(),
            "closed={closed}: base asset, not contracts"
        );
    }
    assert!(calls.iter().any(|c| matches!(c,
        SinkCall::BarCloseTick { symbol, price: px, .. } if symbol == "BTCUSD_PERP.P" && *px == 75640.0)));
}

/// **The COIN-M mark stream states the mark AND the funding rate**: a perp's bars pair it, on the COIN-M
/// table it dials `dstream`'s market path, and the perpetual's frame carries `r`/`T`, so the datahub gets the
/// rate for the settlement at `T`. A quarterly's frame (`r` 0, `T` 0) prices the contract and states none.
#[test]
fn the_coin_m_mark_lane_states_the_mark_and_the_funding_rate() {
    let (host, dialled) = venue(PERP_MARK);
    let (mut feeds, sink) = client(coin_m_on("BTCUSD_PERP.P", host));
    feeds.subscribe_bars(Symbol::new("BTCUSD_PERP.P"), one_minute()).expect("held");
    let calls = until(&sink, |calls| calls.iter().any(|c| matches!(c, SinkCall::Funding { .. })));
    assert!(
        targets(&dialled).contains(&"/market/stream?streams=btcusd_perp@markPrice@1s".to_string())
    );
    assert!(
        calls.iter().any(|c| matches!(c,
        SinkCall::MarkTick { symbol, price: px, timestamp: ts, .. }
            if symbol == "BTCUSD_PERP.P" && *px == 75639.9 && *ts == 1794160197000)),
        "{calls:?}"
    );
    let funding = calls
        .iter()
        .find_map(|c| match c {
            SinkCall::Funding { symbol, funding, .. } => Some((symbol.clone(), funding.clone())),
            _ => None,
        })
        .expect("a funding rate");
    assert_eq!(funding.0, "BTCUSD_PERP.P");
    assert_eq!(
        (funding.1.symbol.as_str(), funding.1.rate, funding.1.timestamp, funding.1.next_timestamp),
        ("BTCUSD_PERP.P", 0.0000371, 1794160197000, Some(1794182400000))
    );

    let (host, _) = venue(QUARTERLY_MARK);
    let (mut feeds, sink) = client(coin_m_on("BTCUSD_261225.P", host));
    feeds.subscribe_bars(Symbol::new("BTCUSD_261225.P"), one_minute()).expect("held");
    let calls = until(&sink, |calls| calls.iter().any(|c| matches!(c, SinkCall::MarkTick { .. })));
    assert!(calls.iter().any(|c| matches!(c,
        SinkCall::MarkTick { symbol, price: px, .. } if symbol == "BTCUSD_261225.P" && *px == 76233.34704826)));
    assert!(!calls.iter().any(|c| matches!(c, SinkCall::Funding { .. })), "{calls:?}");
}

/// **The COIN-M trade lane rides `@trade` on `dstream`'s public path** (one tick is one single fill, the
/// owner's ruling of 2026-12-02): each fill reaches the sink as one trade under the series label (sizes in
/// contracts).
#[test]
fn the_coin_m_trade_lane_rides_the_raw_trade_stream() {
    let (host, dialled) = venue(TRADES);
    let (mut feeds, sink) = client(coin_m_on("BTCUSD_PERP.P", host));
    feeds.subscribe_trades(Symbol::new("BTCUSD_PERP.P")).expect("held");
    let calls = until(&sink, |calls| {
        calls.iter().filter(|c| matches!(c, SinkCall::Trade { .. })).count() >= 2
    });
    assert_eq!(targets(&dialled), ["/public/stream?streams=btcusd_perp@trade"]);
    let trades: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            SinkCall::Trade { symbol, trade, .. } => Some((
                symbol.as_str(),
                trade.timestamp,
                trade.price,
                trade.size,
                trade.is_buyer_maker,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        trades,
        [
            ("BTCUSD_PERP.P", 1794160198676, 75640.0, 18.0, false),
            ("BTCUSD_PERP.P", 1794160205952, 75639.9, 2.0, true)
        ]
    );
}
