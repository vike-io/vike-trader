//! Live Bybit-V5 public MARKET data decoders (R8 HFT track): `orderbook.*` (snapshot then deltas) → the `L2Book`
//! fold, `publicTrade` → `TickTrade`. Formats per the Bybit V5 WS docs; the live smoke verifies them against the real
//! stream.
//!
//! The streams run on the one market-data engine (`crate::feed::bus`'s `BybitBus`): the tick pump the gatewayhub hosts
//! (`vike_bridge_core::data_client::bus::client::hold_ticks`) holds the `orderbook.50` book, the `orderbook.1` top of
//! book and the `publicTrade` tape, each on its own connection at today's numbers, with the DOM's `orderbook.200` and
//! every session's lanes on the same engine.
//!
//! ⚠ **The pump DISCLOSES its link state** (`vike_bridge_core::data_client::bus::client::DataClientBusTicks`): one
//! `Disconnected` per outage of its BOOK stream, `Stale` when the book stops updating behind a live socket, and one
//! `Live` on the first book back — because it is the lane `vike-tradehub`'s CEX start actually subscribes, and
//! therefore the only one through which the connection-state dead-man (`vike_execution::link_deadman::DeadManLinkConfig`) can hear a
//! bybit link die on that daemon.

pub mod trades;

use serde_json::Value;

use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::parse_levels;
use vike_bridge_core::is_valid_trade;
use vike_bridge_core::json::str_f64;
use vike_marketdata::{L2Book, L2BookDeltaDecision, L2BookLevel, L2BookSequencePolicy, TickTrade};

use crate::feed::decode::{BookKind, FeedScan, scan_frame};

/// Bybit drops a client that doesn't ping within ~20 s, so EVERY market-data connection (the books, the top, the
/// tape, the klines, the mark) sends this at its row's cadence (`crate::feed::bus`'s `BybitBus` session options,
/// `vike_bridge_core::websocket_session::spec::row`); its `pong` reply is what keeps the idle watchdog quiet on a
/// quiet stream.
pub const KEEPALIVE: &str = r#"{"op":"ping"}"#;

/// `publicTrade` datum (`{T,p,v,S}`) → TickTrade. `S` is the taker side, so a taker "Sell" means
/// the buyer was the maker. `None` for a print [`is_valid_trade`] refuses (a zero, negative, NaN or
/// infinite price or size), as the recorded tape refuses it.
pub fn decode_trade(d: &Value, symbol: &str) -> Option<TickTrade> {
    let (price, size) = (str_f64(d.get("p"))?, str_f64(d.get("v"))?);
    if !is_valid_trade(price, size) {
        return None;
    }
    Some(TickTrade {
        timestamp: d.get("T").and_then(Value::as_i64).unwrap_or(0),
        // Not stamped here: a holder stamps at receive.
        local_timestamp: 0,
        price,
        size,
        is_buyer_maker: d.get("S").and_then(Value::as_str) == Some("Sell"),
        symbol: symbol.into(),
    })
}

/// Route ONE Bybit WS text frame to a lane, folding `orderbook` snapshot/delta into `book`, as one
/// [`DataClientEvent`]: EVERY print of a `publicTrade` frame (`Trades`, never empty); the book changed,
/// with the frame's top-level venue `ts`; a seq gap (`Resync`: a forward `u` jump or a
/// counter restart, the delta NOT folded, the book must re-seed); or nothing. Pure
/// over `book` — testable without a socket.
///
/// Bybit `orderbook.*` deltas increment `u` by exactly 1, so the delta arm consults the shared
/// [`vike_marketdata::L2Book::delta_decision`] law under [`L2BookSequencePolicy::Strict`] (the SAME decision
/// replay runs over recorded books): in-sequence folds, a duplicate (`u == last_sequence`) is
/// [`DataClientEvent::Ignored`], and anything else — a dropped frame OR a venue-restart `u` regression
/// (Bybit signals restarts by resetting `u`, e.g. a `u=1` delta) — is [`DataClientEvent::Resync`]
/// instead of silently corrupting the book until the timed reseed.
///
/// The frame is read by `feed::decode::scan_frame` first — straight into the book diff or the
/// trades, no `Value` tree — and only a frame that scan DECLINES (anything but the exact shape the
/// venue sends) reaches the `Value` decoder below, so the answer is the same on every input.
pub fn route_frame(text: &str, symbol: &str, book: &mut L2Book) -> DataClientEvent {
    match scan_frame(text, symbol) {
        // The scan's prints meet the same guard `decode_trade` applies on the `Value` path.
        Ok(FeedScan::Trades(mut t)) => {
            t.retain(|t| is_valid_trade(t.price, t.size));
            if t.is_empty() { DataClientEvent::Ignored } else { DataClientEvent::Trades(t) }
        }
        Ok(FeedScan::Ignored) => DataClientEvent::Ignored,
        Ok(FeedScan::Book(f)) => {
            let ts_ms = f.timestamp_ms;
            match f.kind {
                BookKind::Snapshot => {
                    book.apply_snapshot(f.u, &f.bids, &f.asks);
                    DataClientEvent::BookUpdated { timestamp_ms: ts_ms }
                }
                BookKind::Delta => match book.delta_decision(f.u, L2BookSequencePolicy::Strict) {
                    L2BookDeltaDecision::Apply => {
                        book.apply_delta(f.u, &f.bids, &f.asks);
                        DataClientEvent::BookUpdated { timestamp_ms: ts_ms }
                    }
                    L2BookDeltaDecision::Stale => DataClientEvent::Ignored,
                    L2BookDeltaDecision::Gap => DataClientEvent::Resync,
                },
            }
        }
        Err(_) => route_frame_value(text, symbol, book),
    }
}

/// The `Value` decode of one Bybit frame: the fallback for every frame the typed scan declines.
fn route_frame_value(text: &str, symbol: &str, book: &mut L2Book) -> DataClientEvent {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return DataClientEvent::Ignored;
    };
    let Some(topic) = v.get("topic").and_then(Value::as_str) else {
        return DataClientEvent::Ignored; // subscribe acks carry no topic
    };
    if topic.starts_with("orderbook.") {
        let message_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        let Some(data) = v.get("data") else {
            return DataClientEvent::Ignored;
        };
        let u = data.get("u").and_then(Value::as_u64).unwrap_or(0);
        let (b, a) = (parse_levels(data.get("b")), parse_levels(data.get("a")));
        let ts_ms = v.get("ts").and_then(Value::as_i64).unwrap_or(0);
        match message_type {
            "snapshot" => {
                book.apply_snapshot(u, &b, &a);
                DataClientEvent::BookUpdated { timestamp_ms: ts_ms }
            }
            "delta" => match book.delta_decision(u, L2BookSequencePolicy::Strict) {
                L2BookDeltaDecision::Apply => {
                    book.apply_delta(u, &b, &a);
                    DataClientEvent::BookUpdated { timestamp_ms: ts_ms }
                }
                L2BookDeltaDecision::Stale => DataClientEvent::Ignored, // duplicate — book stays trustworthy
                L2BookDeltaDecision::Gap => DataClientEvent::Resync, // dropped frames / venue restart
            },
            _ => DataClientEvent::Ignored, // unknown type
        }
    } else if topic.starts_with("publicTrade") {
        // EVERY readable row, in frame order (a row it cannot read is dropped, the others stay).
        let trades: Vec<TickTrade> = v
            .get("data")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(|d| decode_trade(d, symbol)).collect())
            .unwrap_or_default();
        if trades.is_empty() { DataClientEvent::Ignored } else { DataClientEvent::Trades(trades) }
    } else {
        DataClientEvent::Ignored
    }
}

/// Parse a Bybit `orderbook` SNAPSHOT frame's raw levels + sequence. `None` if the frame isn't an
/// orderbook snapshot (a delta, ack, or trade): the `Value` fallback of the engine's whole-book read
/// (`crate::feed::depth`'s `whole_book`), for a snapshot the typed scan declined.
pub fn parse_orderbook_snapshot(text: &str) -> Option<(u64, Vec<L2BookLevel>, Vec<L2BookLevel>)> {
    let v: Value = serde_json::from_str(text).ok()?;
    if !v.get("topic").and_then(Value::as_str)?.starts_with("orderbook.") {
        return None;
    }
    if v.get("type").and_then(Value::as_str) != Some("snapshot") {
        return None;
    }
    let data = v.get("data")?;
    let u = data.get("u").and_then(Value::as_u64).unwrap_or(0);
    Some((u, parse_levels(data.get("b")), parse_levels(data.get("a"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn public_trade_decodes_taker_side() {
        let frame = serde_json::json!({
            "topic": "publicTrade.BTCUSDT",
            "data": [{"T": 1700, "s": "BTCUSDT", "S": "Sell", "v": "0.4", "p": "60000.7"}]
        })
        .to_string();
        let mut book = L2Book::new(0.1);
        match route_frame(&frame, "BTCUSDT", &mut book) {
            DataClientEvent::Trades(trades) => {
                assert_eq!(trades.len(), 1);
                let t = &trades[0];
                assert_eq!(t.timestamp, 1700);
                assert_eq!(t.price, 60000.7);
                assert_eq!(t.size, 0.4);
                assert!(t.is_buyer_maker, "taker Sell → buyer was the maker");
            }
            other => panic!("expected Trades, got {other:?}"),
        }
    }

    /// The decoder refuses the prints the recorded tape refuses ([`is_valid_trade`]): a zero price, a
    /// negative size and a `NaN` price each drop their row, and the readable row stays.
    #[test]
    fn a_print_the_trade_guard_refuses_is_dropped() {
        let frame = serde_json::json!({
            "topic": "publicTrade.BTCUSDT", "type": "snapshot", "ts": 1700,
            "data": [
                {"T": 1, "s": "BTCUSDT", "S": "Buy", "v": "0.4", "p": "0"},
                {"T": 2, "s": "BTCUSDT", "S": "Buy", "v": "-0.4", "p": "60000.7"},
                {"T": 3, "s": "BTCUSDT", "S": "Buy", "v": "0.4", "p": "NaN"},
                {"T": 4, "s": "BTCUSDT", "S": "Sell", "v": "0.4", "p": "60000.7"},
            ]
        })
        .to_string();
        match route_frame(&frame, "BTCUSDT", &mut L2Book::new(0.1)) {
            DataClientEvent::Trades(trades) => {
                assert_eq!(trades.iter().map(|t| t.timestamp).collect::<Vec<_>>(), [4]);
            }
            other => panic!("expected Trades, got {other:?}"),
        }
    }

    #[test]
    fn orderbook_snapshot_then_delta() {
        let mut book = L2Book::new(0.1);
        let snap = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "snapshot",
            "data": {"s":"BTCUSDT","b":[["60000.0","5"],["59999.0","2"]],"a":[["60001.0","4"]],"u":10,"seq":1}
        })
        .to_string();
        assert_eq!(
            route_frame(&snap, "BTCUSDT", &mut book),
            DataClientEvent::BookUpdated { timestamp_ms: 0 }
        );
        assert_eq!(book.best_bid(), Some(L2BookLevel::new(60000.0, 5.0)));
        assert_eq!(book.best_ask(), Some(L2BookLevel::new(60001.0, 4.0)));

        // delta: update best bid qty, remove the ask (size 0)
        let delta = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "delta",
            "data": {"s":"BTCUSDT","b":[["60000.0","8"]],"a":[["60001.0","0"]],"u":11,"seq":2}
        })
        .to_string();
        assert_eq!(
            route_frame(&delta, "BTCUSDT", &mut book),
            DataClientEvent::BookUpdated { timestamp_ms: 0 }
        );
        assert_eq!(book.best_bid(), Some(L2BookLevel::new(60000.0, 8.0)));
        assert_eq!(book.best_ask(), None);

        // stale delta (u <= last_sequence) is dropped
        let stale = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "delta",
            "data": {"s":"BTCUSDT","b":[["60000.0","99"]],"a":[],"u":11,"seq":3}
        })
        .to_string();
        assert_eq!(route_frame(&stale, "BTCUSDT", &mut book), DataClientEvent::Ignored);
        assert_eq!(book.best_bid(), Some(L2BookLevel::new(60000.0, 8.0)), "stale must not apply");
    }

    /// A dropped frame (snapshot u=10, next delta u=12 — Bybit deltas increment `u` by 1) is a
    /// detectable gap: the frame answers `Resync` and the delta is NOT folded into the book —
    /// previously it silently applied (any `u > last_sequence`), corrupting the book until the timed
    /// reseed.
    #[test]
    fn dropped_frame_is_a_resync_and_the_delta_is_not_folded() {
        let mut book = L2Book::new(0.1);
        let snap = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "snapshot",
            "data": {"s":"BTCUSDT","b":[["60000.0","5"]],"a":[["60001.0","4"]],"u":10,"seq":1}
        })
        .to_string();
        assert_eq!(
            route_frame(&snap, "BTCUSDT", &mut book),
            DataClientEvent::BookUpdated { timestamp_ms: 0 }
        );

        // u jumps 10 → 12: the u=11 frame was dropped somewhere upstream
        let gap = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "delta",
            "data": {"s":"BTCUSDT","b":[["60000.0","99"]],"a":[],"u":12,"seq":3}
        })
        .to_string();
        assert_eq!(route_frame(&gap, "BTCUSDT", &mut book), DataClientEvent::Resync);
        assert_eq!(
            book.best_bid(),
            Some(L2BookLevel::new(60000.0, 5.0)),
            "a gapped delta must NOT fold"
        );
        assert_eq!(book.last_sequence, 10, "the book's seq anchor is untouched by a gapped delta");
    }

    /// A `u` REGRESSION (a venue restart resets the counter — Bybit signals restarts with a low
    /// `u`, e.g. `u=1`) is a gap → `Resync`, NOT a stale drop: previously every post-restart
    /// delta read as stale (`u <= last_sequence`) and the book froze until the timed reseed.
    #[test]
    fn u_regression_is_a_resync_not_a_stale_drop() {
        let mut book = L2Book::new(0.1);
        let snap = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "snapshot",
            "data": {"s":"BTCUSDT","b":[["60000.0","5"]],"a":[["60001.0","4"]],"u":1000,"seq":1}
        })
        .to_string();
        assert_eq!(
            route_frame(&snap, "BTCUSDT", &mut book),
            DataClientEvent::BookUpdated { timestamp_ms: 0 }
        );

        let restart = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "delta",
            "data": {"s":"BTCUSDT","b":[["59999.0","1"]],"a":[],"u":1,"seq":2}
        })
        .to_string();
        assert_eq!(route_frame(&restart, "BTCUSDT", &mut book), DataClientEvent::Resync);
        assert_eq!(
            book.best_bid(),
            Some(L2BookLevel::new(60000.0, 5.0)),
            "a regressed delta must NOT fold"
        );
        // an exact duplicate of the last applied u stays a plain stale drop, not a resync storm
        let dup = serde_json::json!({
            "topic": "orderbook.50.BTCUSDT", "type": "delta",
            "data": {"s":"BTCUSDT","b":[["59999.0","1"]],"a":[],"u":1000,"seq":2}
        })
        .to_string();
        assert_eq!(route_frame(&dup, "BTCUSDT", &mut book), DataClientEvent::Ignored);
    }

    #[test]
    fn subscribe_ack_ignored() {
        let mut book = L2Book::new(0.1);
        assert_eq!(
            route_frame(r#"{"success":true,"op":"subscribe"}"#, "BTCUSDT", &mut book),
            DataClientEvent::Ignored
        );
    }

    /// The stop-flag poll of a market-data socket read is the 2 s each copy held as a private `READ_TIMEOUT`
    /// before `vike_bridge_core::websocket_session::spec::READ_POLL` (the venue-free mechanism default, decision
    /// 0160) replaced the copies.
    #[test]
    fn the_sockets_poll_their_stop_flag_every_two_seconds() {
        assert_eq!(vike_bridge_core::websocket_session::spec::READ_POLL, Duration::from_secs(2));
    }
}
