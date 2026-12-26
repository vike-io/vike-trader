//! The kline stream's frame classifier (the `kline.<code>.<SYMBOL>` topic on the one market-data engine,
//! `crate::feed::bus`'s `BybitBus`), and the subscribe-outcome envelope every bybit stream shares.

use serde::Deserialize;
use serde_json::Value;
use vike_bridge_core::data_client::event::BarKline;
use vike_bridge_core::feed_frame::FeedFrame;
use vike_bridge_core::klines::kline_to_bar;
use vike_marketdata::Bar;

/// One Bybit `kline` datum. Named fields, so the wire order (`open,close,high,low`) is irrelevant;
/// `start` is the bar-open ms and `confirm` is Bybit's CLOSED marker. o/h/l/c/v are decimal strings
/// preserved to their exact f64 bits on parse.
#[derive(Deserialize)]
struct KlineData {
    start: i64,
    open: String,
    high: String,
    low: String,
    close: String,
    volume: String,
    confirm: bool,
}

#[derive(Deserialize)]
struct KlineMessage {
    topic: String,
    data: Vec<KlineData>,
}

/// The subscribe OUTCOME envelope every stream on this socket shares (net-hardening br7), classified
/// BEFORE a stream's own decode: a frame carrying an `op` is never data. `{op:"subscribe",
/// success:true}` is [`FeedFrame::Ack`]; `success:false` an attributable [`FeedFrame::Error`] carrying
/// Bybit's `ret_msg` (it was silently dropped); any other op (a `ping`/`pong` keepalive reply) is
/// [`FeedFrame::Ignored`]. `None`: no `op`, so the stream decodes the frame as data.
pub(super) fn subscribe_envelope<T>(v: &Value) -> Option<FeedFrame<T>> {
    let op = v.get("op").and_then(Value::as_str)?;
    if op != "subscribe" {
        return Some(FeedFrame::Ignored);
    }
    Some(if v.get("success").and_then(Value::as_bool).unwrap_or(false) {
        FeedFrame::Ack
    } else {
        let msg = v.get("ret_msg").and_then(Value::as_str).unwrap_or("(no message)");
        FeedFrame::Error(format!("Bybit subscribe rejected: {msg}"))
    })
}

/// One kline datum → a [`Bar`] via the shared binance `kline_to_bar`, so bars are the SAME shape
/// across venues. `None` if any required price string fails to parse; volume defaults to 0.0.
fn data_to_bar(k: &KlineData) -> Option<Bar> {
    Some(kline_to_bar(
        k.start,
        k.open.parse::<f64>().ok()?,
        k.high.parse::<f64>().ok()?,
        k.low.parse::<f64>().ok()?,
        k.close.parse::<f64>().ok()?,
        k.volume.parse::<f64>().unwrap_or(0.0),
    ))
}

/// Route ONE Bybit WS text frame → a classified kline frame. Pure — testable without a socket. The
/// subscribe OUTCOME envelope is classified FIRST ([`subscribe_envelope`]). Otherwise a `kline.*`
/// frame's first datum maps to a [`Bar`] in a [`BarKline`] whose `closed` is the venue's `confirm`.
/// Non-JSON keepalives and non-kline topics → [`FeedFrame::Ignored`].
pub fn route_frame(text: &str) -> FeedFrame<BarKline> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return FeedFrame::Ignored; // bare-text "ping"/"pong" keepalive is not JSON
    };
    if let Some(envelope) = subscribe_envelope(&v) {
        return envelope;
    }
    // A kline data frame: {topic, data:[kline]} (the non-`op` JSON path).
    let Ok(msg) = serde_json::from_value::<KlineMessage>(v) else {
        return FeedFrame::Ignored;
    };
    if !msg.topic.starts_with("kline.") {
        return FeedFrame::Ignored;
    }
    let Some(k) = msg.data.first() else {
        return FeedFrame::Ignored;
    };
    let Some(bar) = data_to_bar(k) else {
        return FeedFrame::Ignored;
    };
    FeedFrame::Data(BarKline { bar, closed: k.confirm })
}
