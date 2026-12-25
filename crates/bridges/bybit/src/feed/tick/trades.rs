//! The trade tape's decoder: the `publicTrade` stream on the one market-data engine (`crate::feed::bus`'s
//! `BybitBus`), which the session clients' tapes and the tick pump hold alike.

use serde_json::Value;
use vike_bridge_core::feed_frame::{FeedFrame, route_rows};
use vike_bridge_core::is_valid_trade;
use vike_marketdata::TickTrade;

use crate::feed::bar::subscribe_envelope;

// --- Trades feed (live prints) ---------------------------------------------------------------
// Bybit V5 `publicTrade.<SYMBOL>` channel: executed prints (no snapshot/seed — a live-only tape,
// unlike the `kline.*`/`orderbook.*` channels which each have a REST/WS seed counterpart). Same
// subscribe shape as the kline stream (`{"op":"subscribe",...}`) and the SAME spot-vs-linear split: a
// `.P`-suffixed perp symbol's topic names the exchange symbol and rides its book's socket, while spot
// stays on the spot one (see `websocket_host`). Feeds `vike_marketdata::TickTrade` through
// `DataClientSink::trade`, the input the app's client-side tick/volume-bar aggregation reads.
//
// **Perp re-labeling.** The linear-perp wire `s` is the plain exchange symbol (`BTCUSDT`, no `.P`),
// but the app's `TickStore` keys the tape on `tick.symbol` (NOT the sink `symbol` arg) — so every
// holder relabels each print with its own name before it emits (the engine's lane, the pump), or a
// perp's prints would collide with its spot twin's key.
//
// Wire shape: `{"topic":"publicTrade.BTCUSDT","type":"snapshot","data":[{"T":<ms ts>,"s":"BTCUSDT",
// "S":"Buy"|"Sell","v":"<size>","p":"<price>","L":"...","i":"...","BT":false}]}` — a push may carry
// more than one print per frame. Field mapping (mirrors binance's `@aggTrade` / okx's `trades`
// mappers so every venue's ticks are shaped identically):
//
// | wire key | -> | `TickTrade` field |
// |----------|----|--------------------|
// | `p`      |    | `price` — decimal STRING -> f64 |
// | `v`      |    | `size` — decimal STRING -> f64 |
// | `T`      |    | `ts` — epoch-ms, a JSON NUMBER (unlike okx's decimal-string ts) -> i64 |
// | `S`      |    | `is_buyer_maker` — Bybit's `S` is the TAKER/aggressor side; Binance's `m` |
// |          |    | convention is `true` exactly when the BUYER was the MAKER (i.e. the |
// |          |    | taker/aggressor SOLD) — so `S=="Sell"` -> `true`, `S=="Buy"` -> `false`. |
// |          |    | (Identical to `crate::feed::tick::decode_trade`'s `S == "Sell"` rule.) |
// | `s`      |    | `symbol` — read off the per-row wire field. |
// | `i`/`L`  |    | (trade-id / tick-direction — not carried; `vike_marketdata::TickTrade` has neither) |
//
// `local_ts` is stamped by the pump at receive time (0 from the pure mapper — deterministic/
// testable, same "0 = not stamped" convention the binance/okx mappers document).
//
// **Non-finite/non-positive guard:** a decoded price/size that fails to parse, is non-finite, or is
// `<= 0.0` is rejected in place (`vike_bridge_core::is_valid_trade`, the one guard every venue's
// trade decoder applies — a downstream volume fold would spin on `+Inf` or corrupt on a zero/garbage
// size).

/// One `publicTrade` channel data row -> a `TickTrade` (`local_ts` left at the "not stamped"
/// sentinel `0` — the pump stamps machine receive time just before each `sink.trade` emit, same
/// convention as the binance/okx mappers). `None` on a missing/unparseable field, a
/// non-finite/non-positive price or size, or an unrecognized `S` side.
fn row_to_trade_tick(row: &Value) -> Option<TickTrade> {
    let symbol = row.get("s").and_then(Value::as_str)?;
    let price = row.get("p").and_then(Value::as_str)?.parse::<f64>().ok()?;
    let size = row.get("v").and_then(Value::as_str)?.parse::<f64>().ok()?;
    if !is_valid_trade(price, size) {
        return None;
    }
    // Bybit sends `T` as a JSON number (epoch-ms), unlike okx's decimal-string `ts`.
    let ts = row.get("T").and_then(Value::as_i64)?;
    let is_buyer_maker = match row.get("S").and_then(Value::as_str)? {
        "Sell" => true, // taker SOLD -> the buyer was the MAKER (Binance `m` convention)
        "Buy" => false,
        _ => return None,
    };
    Some(TickTrade {
        timestamp: ts,
        local_timestamp: 0,
        price,
        size,
        is_buyer_maker,
        symbol: symbol.into(),
    })
}

/// PURE: one Bybit `publicTrade` channel WS push -> zero or more `TickTrade`s (fixture-tested, no
/// socket). Anything that is not a `publicTrade`-topic data push — another topic, a subscribe
/// ack/reject envelope (which carries `op`, not `topic`), or a frame with no/empty `data` array —
/// yields an empty vec; a malformed/unparseable individual row is skipped in place rather than
/// failing the whole push (mirrors okx's `parse_trades` per-element tolerance).
pub fn parse_trades(payload: &Value) -> Vec<TickTrade> {
    let topic = payload.get("topic").and_then(Value::as_str);
    if !topic.is_some_and(|t| t.starts_with("publicTrade")) {
        return Vec::new();
    }
    let Some(rows) = payload.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter().filter_map(row_to_trade_tick).collect()
}

/// The trade stream's classifier: ONE raw WS text frame through [`route_rows`]: the subscribe OUTCOME envelope
/// first ([`subscribe_envelope`]), then [`parse_trades`]; an empty result (non-trades topic, or every row malformed)
/// is [`FeedFrame::Ignored`]. The engine's decode hands its prints on (`crate::feed::bus`'s `BybitBus`).
pub(crate) fn route_trades_frame(text: &str) -> FeedFrame<Vec<TickTrade>> {
    route_rows(text, subscribe_envelope, parse_trades)
}
