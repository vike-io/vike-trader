//! The quote half of [`crate::feed::OandaBus`]: ONE chunked-HTTP pricing stream per account
//! (`GET /v3/accounts/{id}/pricing/stream?instruments=A,B`) carries every quote stream the account's engine holds. Its
//! instrument list is fixed at open, so the engine's row is a `Reopen` one: a pair that joins or leaves dials a stream
//! carrying the new list while the old one serves, and swaps at its next line (make before break).
//!
//! The dial is this module's ([`pricing_dial`]): the engine's connection thread calls it inside the shared market
//! driver's connect (`vike_bridge_core::websocket_session::market`'s `run_market_on`), which owns the fixed 3 s redial,
//! the idle watchdog and the session's `Live`/`Error` edges. It opens the GET with the account's Bearer token through
//! [`streaming_agent`] and hands the body read as lines (`vike_bridge_core::websocket_session::user::line_stream`'s
//! `LineStream`). A failed open says how it failed (`crate::feed::answered_says`): a 4xx OANDA answered (the 401 it
//! sends now and then to a good token, a refused instrument) is `Stale`, a transport failure or a 5xx a `GapStart`. Its
//! words name the cause and never the URL (it carries the account id: `describe_dial_error`).
//!
//! ## The heartbeat is the watchdog's clock
//! The pricing stream interleaves `{"type":"HEARTBEAT"}` lines (~every 5 s) with `PRICE` lines. A heartbeat is the
//! CONNECTION's frame ([`pricing_frame_stream`]): it proves the body alive and keeps the driver's idle watchdog (the
//! market lane's `idle_threshold`, 4 missed heartbeats) quiet, and it is no stream's data. A `PRICE` is its
//! instrument's stream's ([`pricing_decode`]), so a quote stream's freshness (`crate::feed::FRESHNESS_THRESHOLD_QUOTES`)
//! ages behind a heartbeating body that serves no price: one `Stale`, `Live` at the next price.

use std::borrow::Cow;
use std::io::BufReader;
use std::sync::Arc;

use serde_json::Value;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDial, DataClientBusDialError, DataClientBusFrame,
};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketStream;
use vike_bridge_core::websocket_session::user::line_stream::{LineFraming, LineStream};
use vike_venues::venue_timings;

use crate::config::OandaConfig;
use crate::execution::user_data::describe_dial_error;
use crate::feed::answered_says;
use crate::feed::decode::{PricingFrame, decode_pricing_frame};

/// The streaming agent: idle-bounded reads (the market lane's `idle_threshold`), bounded dial (its
/// `dial_timeout`, so a black-holed route can never hold a feed thread for the OS's own SYN
/// ladder), the wait for the response head (its `response_timeout`, which is NOT the dial: both are
/// 10 s today and they are separate facts) and, like the transactions stream's agent, non-2xx AS A
/// RESPONSE (`StatusPolicy::Response`), so a rejected open is classified by status instead of blurring into the
/// transport arm. The bounds are the market lane of `vike_venues::venue_timings::OANDA`.
/// ⚠ The head wait is `timeout_recv_response` and the idle bound `timeout_per_read`, never
/// `timeout_recv_body`: in ureq 3.5 that is a total budget on the whole body, which would end a healthy
/// stream that many seconds after its head (`crate::execution::user_data`'s `transactions_agent` has
/// the mechanism). The per-read bound caps the head wait too, which is why it is the idle bound and not the pump's
/// shorter poll: the pump reads one line per read, and the first read that waits it out trips the pump's idle
/// watchdog (the pump row's `read_timeout` and `idle_threshold` are this one bound).
/// Built by `crates/vike-transport/src/http.rs`'s `stream_agent` (no total timeout, no redirect: a 3xx on the
/// credentialed open is a non-2xx response, never a second request) for the same reason
/// [`crate::execution::user_data`]'s is: a chunked GET cannot live under
/// `vike_transport::http::blocking_agent`'s global request timeout.
pub(super) fn streaming_agent() -> ureq::Agent {
    let market = venue_timings::OANDA.market();
    vike_transport::http::stream_agent(
        market.dial_timeout(),
        Some(market.response_timeout()),
        market.idle_threshold(),
        vike_transport::http::StatusPolicy::Response,
    )
}

/// Open the pricing stream at `url`: the body's lines, or the failed open in words that name its cause (the status,
/// or the bound that expired), never the URL, said as OANDA's answer (a 4xx) or a transport failure.
fn open_pricing_stream(
    agent: &ureq::Agent,
    url: &str,
    bearer: &str,
) -> Result<LineStream<BufReader<ureq::BodyReader<'static>>>, DataClientBusDialError> {
    let market = venue_timings::OANDA.market();
    let response = agent
        .get(url)
        .header("Authorization", bearer)
        .header("Accept-Datetime-Format", "UNIX")
        .call()
        .map_err(|e| {
            let http = if let ureq::Error::StatusCode(code) = &e { *code } else { 0 };
            answered_says(describe_dial_error(e, market), http)
        })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        let why = describe_dial_error(ureq::Error::StatusCode(status), market);
        return Err(answered_says(why, status));
    }
    let reader = BufReader::new(response.into_body().into_reader());
    Ok(LineStream::new(reader, LineFraming::NewlineDelimitedJson))
}

/// **The engine's dial of `config`'s account**: each call opens the pricing stream at the engine's URL (its
/// `instruments=` list the connection's streams) with the account's Bearer token, through one [`streaming_agent`].
pub(crate) fn pricing_dial(config: &OandaConfig) -> DataClientBusDial {
    let agent = streaming_agent();
    let bearer = format!("Bearer {}", config.api_token.expose());
    Arc::new(move |url, _opts| {
        let lines = open_pricing_stream(&agent, url, &bearer)?;
        Ok(Box::new(lines) as Box<dyn WebsocketSessionMarketStream + Send>)
    })
}

/// Which stream one pricing line belongs to: a `PRICE` is its instrument's, a `HEARTBEAT` the connection's (the
/// module doc), anything else no stream's.
pub(super) fn pricing_frame_stream(frame: &str) -> DataClientBusFrame<'static> {
    let Ok(v) = serde_json::from_str::<Value>(frame) else { return DataClientBusFrame::Unnamed };
    if v.get("type").and_then(Value::as_str) == Some("HEARTBEAT") {
        return DataClientBusFrame::Control;
    }
    match v.get("instrument").and_then(Value::as_str) {
        Some(instrument) => DataClientBusFrame::Stream(Cow::Owned(instrument.to_string())),
        None => DataClientBusFrame::Unnamed,
    }
}

/// One `PRICE` line's quote (`decode_pricing_frame`'s), into `out`: the session lane labels it with its own symbol and
/// stamps its receive time; a one-sided or unreadable line holds none.
pub(super) fn pricing_decode(frame: &str, out: &mut dyn FnMut(DataClientEvent, u64)) {
    let Ok(v) = serde_json::from_str::<Value>(frame) else { return };
    if let PricingFrame::Quote(quote) = decode_pricing_frame(&v) {
        out(DataClientEvent::Quote(quote), 0);
    }
}
