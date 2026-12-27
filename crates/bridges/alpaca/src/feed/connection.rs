//! **The dial of a market-data route** ([`route_dial`]): what the engine's ONE connection of a route opens with, and
//! the stream it reads (`RouteStream`).
//!
//! Alpaca allows one connection per key per stream (a second gets `406 connection limit exceeded`, the module doc of
//! [`crate::feed`]); the engine keeps it to one (`DataClientBusVenue::ONE_CONNECTION`, the row's `max_connections`),
//! and every key of the route is a `subscribe` message on it.
//!
//! - **One dial, the bounded one.** The Bearer is minted (the seam's own token, the crate's `CLAUDE.md`), the socket
//!   dialled under the pump row's `connect_timeout` (`connect_market_socket`), and the OAuth auth frame sent without
//!   waiting for its ack: a refused key is the venue's `error` frame and its close. A mint the venue ANSWERED with a
//!   refusal is the engine's answered end (`DataClientBusEnd::Answered`: `Stale`, never a gap); a mint never reached
//!   and a dial that failed are a transport end.
//! - **One message a frame.** Alpaca batches several messages (of several keys) in one JSON array; the engine routes a
//!   frame to ONE stream, so the stream hands it each message of a batch as a frame of its own.
//! - **The liveness is the socket's.** The server pings and requires the pong, which the stream answers; any inbound
//!   frame, a ping included, is proof of life, so a quiet symbol on a live socket never trips the row's idle bound.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use vike_bridge_core::data_client::bus::engine::{DataClientBusDial, DataClientBusDialError};
use vike_bridge_core::websocket::WebsocketSessionUserStreamTungstenite;
use vike_bridge_core::websocket_session::market::{
    WebsocketSessionMarketStream, WebsocketSessionMarketStreamTungstenite, connect_market_socket,
};
use vike_bridge_core::websocket_session::user::WebsocketSessionUserError;

use super::auth_frame;
use crate::transport::sign::{AuthError, TokenSource};

/// The engine's dial of a route: the Bearer from `token`, the bounded dial at the route's address, the auth frame.
pub(super) fn route_dial(token: Arc<TokenSource>) -> DataClientBusDial {
    Arc::new(move |url, opts| {
        let bearer = token.bearer().map_err(|e| match e {
            // The mint answered with a refusal: about the credentials, so no link outage.
            AuthError::Exchange(_) => DataClientBusDialError::answered(e.to_string()),
            AuthError::Transport(_) => DataClientBusDialError::from(e.to_string()),
        })?;
        let socket = connect_market_socket(url, opts.read_timeout, opts.connect_timeout, None)?;
        let mut stream = WebsocketSessionMarketStreamTungstenite::new(
            WebsocketSessionUserStreamTungstenite(socket),
        );
        stream
            .send_text(&auth_frame(&bearer).to_string())
            .map_err(|e| DataClientBusDialError::from(format!("auth send failed: {e:?}")))?;
        Ok(Box::new(RouteStream::new(stream)) as Box<dyn WebsocketSessionMarketStream + Send>)
    })
}

/// A route's socket as the engine reads it: each message of a batch frame its own frame (the module doc).
pub(super) struct RouteStream<S> {
    socket: S,
    /// The rest of a batch, its messages in order.
    batch: VecDeque<String>,
}

impl<S: WebsocketSessionMarketStream> RouteStream<S> {
    pub(super) fn new(socket: S) -> Self {
        Self { socket, batch: VecDeque::new() }
    }
}

/// `frame`'s messages, one a frame: a batch of several split into one-message arrays, any other frame as it came.
fn messages(frame: String) -> Vec<String> {
    match serde_json::from_str::<Vec<serde_json::Value>>(&frame) {
        Ok(batch) if batch.len() > 1 => {
            batch.iter().map(|m| serde_json::Value::Array(vec![m.clone()]).to_string()).collect()
        }
        _ => vec![frame],
    }
}

impl<S: WebsocketSessionMarketStream> WebsocketSessionMarketStream for RouteStream<S> {
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        if let Some(message) = self.batch.pop_front() {
            return Ok(message);
        }
        let mut batch = messages(self.socket.read_frame()?).into_iter();
        let first = batch.next().unwrap_or_default();
        self.batch.extend(batch);
        Ok(first)
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        self.socket.send_text(s)
    }

    fn since_last_frame(&self) -> Duration {
        self.socket.since_last_frame()
    }
}

#[path = "connection_tests.rs"]
#[cfg(test)]
mod connection_tests;
