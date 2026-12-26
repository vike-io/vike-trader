//! Live OKX V5 market data on the one market-data engine (decision 0333): [`bus::OkxBus`], okx's half of the engine
//! (`vike_bridge_core::data_client::bus::engine::DataClientBusEngine`), whose session clients
//! (`vike_bridge_core::data_client::bus::client::DataClientBusClient`, the [`vike_data::DataClient`]) and tick pump
//! (`vike_bridge_core::data_client::bus::client::hold_ticks`) hold candles, mark, trades, the top of book and the books.
//!
//! One file per class beside this root, each holding its decoder: `bar` (candles, their REST warm-up the newest closed
//! candles), `mark` (the mark-price channel and its funding twin: a `*-SWAP` bars subscription ALSO holds the mark
//! stream feeding the REAL-mark verb `mark_tick`, default ON, the venue's `mark_streams` row), `tick::trades` (the
//! tape), `tick` (the `bbo-tbt` top of book) and `depth` (the `books` DOM and the `books5` pump book). This root keeps
//! the subscribe-outcome envelope every stream classifies and the venue's announced close.
//!
//! The engine owns the rest: the connections (one per stream at today's numbers), the session driver with this venue's
//! pump row (the subscribe-ack watchdog, the keepalive cadence, the idle watchdog, the stop poll, the backoff), the
//! books and their re-seeds, the status words (`LIVE · OKX`), and the one place a decoded event reaches the sink.
//! Every connection pings with [`crate::feed::tick::KEEPALIVE`]: OKX cuts a socket that pushed nothing for 30 s, which a
//! quiet instrument's candle or trades channel does, and the `pong` is what the idle watchdog hears. Every connection
//! reads OKX's `64008` service-upgrade notice ([`market_service_upgrade_notice`]): the pump's planned reconnect.
//!
//! **Closed-bar detection: the `confirm` flag (authoritative — not ts-rollover).** An OKX WS candle
//! datum is the array `[ts, o, h, l, c, vol, volCcy, volCcyQuote, confirm]` — the SAME shape as the
//! REST `history-candles` row — where `confirm` is `"1"` once the candle is FINAL and `"0"` while it
//! is forming. OKX pushes repeated updates to the in-progress candle (so a naive reader sees the same
//! `ts` many times, then a new `ts` on rollover). Rather than *infer* a close from a `ts` rollover
//! (which would emit the previous bar only when the NEXT one starts, and misclassify the current bar
//! until then), this feed reads OKX's explicit `confirm` marker — present in the candle channel and
//! the exact analogue of Binance's kline `x` / Bybit's `confirm`. `confirm=="1"` → CLOSED bar via
//! `close_bar`; else a forming bar via `forming_bar`.
//!
//! Endpoint: the BUSINESS socket ([`crate::feed::tick::PATH_WEBSOCKET_BUSINESS`] on the live `data` `business`
//! row, resolved once by [`bus::OkxBus::new`] like every address here); OKX serves the candle
//! channels nowhere else (the public socket every other stream here dials answers a candle subscribe
//! with a "wrong URL or channel" error). Subscribe:
//! `{"op":"subscribe","args":[{"channel":"candle<bar>","instId":"<SYMBOL>"}]}` where `<bar>` is OKX's
//! bar code ("1m","1H","1Dutc",…) from `crate::history`'s `bar_code` — the SAME map the REST candle fetcher
//! uses.

use serde_json::Value;
use vike_bridge_core::feed_frame::FeedFrame;

mod depth;
pub mod mark;

pub mod bar;
pub mod bus;
pub mod tick;

const VENUE: vike_model::Venue = vike_model::Venue::Okx;

/// The subscribe OUTCOME envelope every stream on this socket shares (net-hardening br7), classified
/// BEFORE a stream's own decode: a frame carrying an `event` is never data. `event:"error"` is an
/// attributable [`FeedFrame::Error`] carrying OKX's `code`+`msg` (it was silently dropped),
/// `event:"subscribe"` is [`FeedFrame::Ack`], any other `event` (e.g. `"unsubscribe"` — not
/// attributable, not a confirm) is [`FeedFrame::Ignored`]. `None`: no `event`, so the stream decodes
/// the frame as data. An OKX subscribe ack also carries `arg.channel` but no `data`, which is why it
/// is caught here rather than left to fall through to a stream's "no data → Ignored" arm.
fn subscribe_envelope<T>(v: &Value) -> Option<FeedFrame<T>> {
    Some(match v.get("event").and_then(Value::as_str)? {
        "error" => {
            let code = v.get("code").and_then(Value::as_str).unwrap_or("?");
            let msg = v.get("msg").and_then(Value::as_str).unwrap_or("(no message)");
            FeedFrame::Error(format!("OKX subscribe error {code}: {msg}"))
        }
        "subscribe" => FeedFrame::Ack,
        _ => FeedFrame::Ignored,
    })
}

/// OKX's announced close on a market socket, the market pump's notice hook on every connection here (the public
/// socket's books, top, trades and mark, the business socket's candles): `{"event":"notice","code":"64008","msg":"The
/// connection will soon be closed for a service upgrade. Please reconnect.","connId":…}`, sent "60 seconds prior to
/// the upgrade of the WebSocket service" on every endpoint (`/ws/v5/public`, `/ws/v5/private`, `/ws/v5/business`; OKX
/// API v5, WebSocket "Notification"). The private sockets read the same frame
/// (`crates/bridges/okx/src/execution/user_data.rs`'s `service_upgrade_notice`). Any other `notice` code is not it.
pub fn market_service_upgrade_notice(text: &str) -> Option<String> {
    if !text.contains("64008") {
        return None; // a data frame is never parsed twice
    }
    let frame: Value = serde_json::from_str(text).ok()?;
    let notice = frame.get("event").and_then(Value::as_str) == Some("notice")
        && frame.get("code").and_then(Value::as_str) == Some("64008");
    notice.then(|| {
        let msg = frame.get("msg").and_then(Value::as_str).unwrap_or("");
        format!("the venue sent notice 64008: {msg}")
    })
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;
