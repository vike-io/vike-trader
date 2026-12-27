//! The candle stream's frame classifier (the `candle<bar>` channel on the BUSINESS socket, on the one market-data
//! engine: `crate::feed::bus`'s `OkxBus`).

use serde_json::Value;
use vike_bridge_core::data_client::event::BarKline;
use vike_bridge_core::feed_frame::FeedFrame;
use vike_bridge_core::klines::kline_to_bar;
use vike_marketdata::Bar;

use super::subscribe_envelope;
use crate::history::volume_column;

/// The candle stream's REST warm-up: the newest this many CLOSED candles (OKX `history-candles` caps a single
/// request at 100 rows).
pub(super) const SEED_LIMIT: usize = 100;

/// The `i`-th element of an OKX candle row as a `&str`, if present and a string.
fn s(r: &[Value], i: usize) -> Option<&str> {
    r.get(i).and_then(Value::as_str)
}

/// One OKX candle row (`[ts,o,h,l,c,vol,volCcy,volCcyQuote,confirm]`, decimal strings) of `instrument`
/// → `(Bar, is_closed)`. `None` if a required field is missing/unparseable. `confirm == "1"` ⇒ the
/// candle is FINAL; the volume is the base coin's column (`crate::history`'s `volume_column`, the one
/// the REST pager reads) and defaults to 0.0 on a parse miss. Uses the shared binance `kline_to_bar`
/// so bars match every venue.
fn row_to_bar(r: &[Value], instrument: &str) -> Option<(Bar, bool)> {
    let ts = s(r, 0)?.parse::<i64>().ok()?;
    let o = s(r, 1)?.parse::<f64>().ok()?;
    let h = s(r, 2)?.parse::<f64>().ok()?;
    let l = s(r, 3)?.parse::<f64>().ok()?;
    let c = s(r, 4)?.parse::<f64>().ok()?;
    let v = s(r, volume_column(instrument)).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
    let confirmed = s(r, 8) == Some("1"); // OKX confirm flag: "1"=closed, "0"=forming
    Some((kline_to_bar(ts, o, h, l, c, v), confirmed))
}

/// Route ONE OKX WS text frame → a classified kline frame. Pure — testable without a socket. The
/// subscribe OUTCOME envelope is classified FIRST ([`subscribe_envelope`]). Otherwise only a
/// `candle*` channel data frame carries a kline, as a [`BarKline`] whose `closed` is `confirm=="1"`.
/// Other channels and the bare-text `pong` keepalive → [`FeedFrame::Ignored`].
pub fn route_frame(text: &str) -> FeedFrame<BarKline> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return FeedFrame::Ignored; // e.g. the bare-text "pong" keepalive is not JSON
    };
    if let Some(envelope) = subscribe_envelope(&v) {
        return envelope;
    }
    let channel = v.get("arg").and_then(|a| a.get("channel")).and_then(Value::as_str);
    if !channel.is_some_and(|c| c.starts_with("candle")) {
        return FeedFrame::Ignored; // non-candle channels
    }
    let Some(row) =
        v.get("data").and_then(Value::as_array).and_then(|d| d.first()).and_then(Value::as_array)
    else {
        return FeedFrame::Ignored;
    };
    // The frame names its instrument (`arg.instId`), whose class picks the base-volume column.
    let instrument =
        v.get("arg").and_then(|a| a.get("instId")).and_then(Value::as_str).unwrap_or("");
    let Some((bar, closed)) = row_to_bar(row, instrument) else {
        return FeedFrame::Ignored;
    };
    FeedFrame::Data(BarKline { bar, closed })
}
