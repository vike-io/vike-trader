//! **One connection's market-channel frames, made the engine's: one frame per token, and the venue's two subscribe
//! forms** ([`WebsocketSessionMarketStreamSplit`], the stream every Polymarket connection of the engine reads).
//!
//! - **One token a frame.** The engine routes a frame to ONE stream, and the channel's frames name several tokens: the
//!   snapshot a subscribe brings is an ARRAY of `book`s, and a `price_change` carries a `price_changes` entry per
//!   token. Each is read here into one frame per token ([`split_frame`]): an array's events one by one, a
//!   `price_change`'s entries grouped by `asset_id` in first-seen order, each group a `price_change` of its own with
//!   the frame's other fields. A frame of one token passes as it came, and so does anything that is not JSON (the
//!   `PONG` to the `PING` keepalive).
//! - **The subscribe forms** (docs.polymarket.com's market channel, `api-reference/wss/market`): a connection's FIRST
//!   message is the `market` subscription, `{"assets_ids":[...],"type":"market"}`; a token added or removed on the
//!   open connection is `{"assets_ids":[...],"operation":"subscribe"|"unsubscribe"}`. The engine writes the second form
//!   at the open and in place alike (`super::PolymarketBus`'s `subscribe_frame`), so the session's first subscribe goes
//!   out here as the `market` form.
//! - **The seed's mark.** Every subscribe brings a `book` snapshot of each token it adds (the docs: "a subsequent
//!   `subscribe` frame ... always sends a `book` snapshot for each outcome ID it adds"), so a token subscribed here has
//!   its next `book` frame marked [`SEED_MARK`]: its streams say their quote again from it (`super::book`).
//!
//! Inner to it is the raw-frame tap (`super::tap`), which sees the frames as the venue sent them.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use serde_json::Value;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketStream;
use vike_bridge_core::websocket_session::user::WebsocketSessionUserError;

/// The field set on a `book` frame that answers a subscribe of its connection (the module doc).
pub const SEED_MARK: &str = "vike_seed";

/// See the module doc.
pub struct WebsocketSessionMarketStreamSplit<S> {
    inner: S,
    /// Split frames not read yet.
    pending: VecDeque<String>,
    /// The session's `market` subscription went out.
    opened: bool,
    /// The tokens whose next `book` frame answers a subscribe of this connection.
    seeds: HashSet<String>,
}

impl<S> WebsocketSessionMarketStreamSplit<S> {
    /// A fresh session's frames over `inner`.
    pub fn new(inner: S) -> Self {
        Self { inner, pending: VecDeque::new(), opened: false, seeds: HashSet::new() }
    }

    /// The message `text` as the venue takes it on this session (the module doc), its tokens noted.
    fn message(&mut self, text: &str) -> String {
        let Ok(Value::Object(mut message)) = serde_json::from_str::<Value>(text) else {
            return text.to_string();
        };
        let assets: Vec<String> = message
            .get("assets_ids")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        match message.get("operation").and_then(Value::as_str) {
            Some("subscribe") => {
                self.seeds.extend(assets);
                if std::mem::replace(&mut self.opened, true) {
                    return text.to_string();
                }
                message.remove("operation");
                message.insert("type".to_string(), Value::from("market"));
                Value::Object(message).to_string()
            }
            Some("unsubscribe") => {
                for asset in &assets {
                    self.seeds.remove(asset);
                }
                text.to_string()
            }
            _ => text.to_string(),
        }
    }
}

impl<S: WebsocketSessionMarketStream> WebsocketSessionMarketStream
    for WebsocketSessionMarketStreamSplit<S>
{
    fn read_frame(&mut self) -> Result<String, WebsocketSessionUserError> {
        loop {
            if let Some(frame) = self.pending.pop_front() {
                return Ok(frame);
            }
            let raw = self.inner.read_frame()?;
            self.pending.extend(split_frame(&raw, &mut self.seeds));
        }
    }

    fn send_text(&mut self, s: &str) -> Result<(), WebsocketSessionUserError> {
        let message = self.message(s);
        self.inner.send_text(&message)
    }

    fn since_last_frame(&self) -> Duration {
        self.inner.since_last_frame()
    }
}

/// `raw` as one frame per token (the module doc); a `book` of a token in `seeds` is marked [`SEED_MARK`] and the
/// token leaves `seeds`.
#[must_use]
pub fn split_frame(raw: &str, seeds: &mut HashSet<String>) -> Vec<String> {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Array(events)) => {
            events.into_iter().flat_map(|event| split_event(event, None, seeds)).collect()
        }
        Ok(event) => split_event(event, Some(raw), seeds),
        Err(_) => vec![raw.to_string()],
    }
}

/// One event as frames: `raw` is its own text when it came alone (passed on as it is when nothing changes).
fn split_event(mut event: Value, raw: Option<&str>, seeds: &mut HashSet<String>) -> Vec<String> {
    let as_is = |event: &Value| raw.map_or_else(|| event.to_string(), str::to_string);
    let kind = event.get("event_type").and_then(Value::as_str);
    let (price_change, book) = (kind == Some("price_change"), kind == Some("book"));
    if price_change && let Some(changes) = event.get("price_changes").and_then(Value::as_array) {
        let mut groups: Vec<(&str, Vec<Value>)> = Vec::new();
        for change in changes {
            let asset = change.get("asset_id").and_then(Value::as_str).unwrap_or_default();
            match groups.iter_mut().find(|(a, _)| *a == asset) {
                Some((_, entries)) => entries.push(change.clone()),
                None => groups.push((asset, vec![change.clone()])),
            }
        }
        if groups.len() > 1 {
            return groups
                .into_iter()
                .map(|(_, entries)| {
                    let mut one = event.clone();
                    one["price_changes"] = Value::Array(entries);
                    one.to_string()
                })
                .collect();
        }
    }
    let seeded = book
        && event.get("asset_id").and_then(Value::as_str).is_some_and(|asset| seeds.remove(asset));
    if seeded && let Value::Object(fields) = &mut event {
        fields.insert(SEED_MARK.to_string(), Value::Bool(true));
        return vec![event.to_string()];
    }
    vec![as_is(&event)]
}
