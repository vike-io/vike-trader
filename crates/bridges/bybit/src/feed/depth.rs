//! Bybit's books on the one market-data engine (`crate::feed::bus`'s `BybitBus`): the `orderbook.<depth>` topics and
//! their fold. A book is a WS `snapshot` then `delta`s, no REST seed: the engine seeds it from the snapshot frame its
//! subscribe brings ([`whole_book`]) and folds every delta into each grid's book ([`fold_books`]).
//!
//! - **The DOM** (`subscribe_depth`) holds `orderbook.`[`DOM_DEPTH`], published [`DEPTH_LEVELS`] a side.
//! - **The tick pump** holds `orderbook.`[`PUMP_DEPTH`] (a delta every 20 ms per symbol) as its book, and
//!   `orderbook.`[`TOP_DEPTH`] as its top of book: a whole level-1 book every frame (bybit's v5 "Orderbook" page:
//!   "level 1 data has `snapshot` message only"; measured 2026-12-18 on ETHUSDT: 853 snapshots in 60 s), folded per
//!   topic into a [`TopHeld`] (its last `u` and its two levels) and quoted only when that top CHANGES ([`top_quote`]),
//!   never through a one-level `L2Book`, whose grid would be inferred from the spread. ⚠ A book unchanged for 3 s is
//!   pushed AGAIN with the same `u` (the same page): a repeat, never a second quote. A (re)subscribe of the topic and
//!   a holder joining it forget the held top (`crate::feed::bus`'s `BybitBus`), so a redial and a joiner hear the top
//!   at the next snapshot, within those 3 s.
//!
//! The four depth timings are this venue's `depth` block in `crates/vike-venues/src/venue_timings.rs` (`BYBIT`), which
//! carries each value and its reason (decision 0160): the 30 s dead-transport watchdog (no frame of ANY kind, a
//! snapshot/delta OR the `{"op":"pong"}` reply to the keepalive; well above the 15 s keepalive cadence, so a quiet book
//! kept alive by ping/pong never false-trips), the 120 s freshness limit (measured 2026-07-11 across the
//! binance/bybit/okx keyless depth feeds: the THINNEST actively-traded pairs gapped 44–47 s), the 3 s backoff, and the
//! 300 s timed re-seed. ⚠ Bybit's `orderbook.*` carries NO checksum, so a dropped or mis-applied `delta` that does NOT
//! break the seq chain corrupts the book silently; the timed re-seed (the topic re-subscribed ON THE SAME SOCKET, its
//! fresh snapshot rebuilding the book, no reconnect and no transport gap) is the only bound on that window.

use vike_bridge_core::data_client::bus::seed::DataClientBusSnapshot;
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::{WebsocketSessionDepthOperation, parse_levels};
use vike_marketdata::{L2Book, L2BookLevel, Symbol, TickQuote};

use crate::feed::decode::{BookFrame, BookKind, FeedScan, scan_frame};

/// Levels per side published to the DOM.
pub(crate) const DEPTH_LEVELS: usize = 200;

/// The DOM's book topic depth: `orderbook.200`.
pub(crate) const DOM_DEPTH: u32 = 200;

/// The tick pump's book topic depth: `orderbook.50`.
pub(crate) const PUMP_DEPTH: u32 = 50;

/// The top of book's topic depth: `orderbook.1`.
pub(crate) const TOP_DEPTH: u32 = 1;

/// One `orderbook.1` topic's held top of book: the last `u` and the best bid and ask it left (`None`: an empty side).
/// Unseeded until a `snapshot`, and again after a gap.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct TopHeld {
    seeded: bool,
    u: u64,
    bid: Option<L2BookLevel>,
    ask: Option<L2BookLevel>,
}

/// One `orderbook` frame read but not applied: the typed scan, else the `Value` decode of the same text; `None` for any
/// other frame.
pub(crate) fn book_frame(text: &str) -> Option<BookFrame> {
    match scan_frame(text, "") {
        Ok(FeedScan::Book(f)) => Some(f),
        Ok(_) => None,
        Err(_) => {
            let v: serde_json::Value = serde_json::from_str(text).ok()?;
            let kind = match v.get("type")?.as_str()? {
                "snapshot" => BookKind::Snapshot,
                "delta" => BookKind::Delta,
                _ => return None,
            };
            let data = v.get("data")?;
            Some(BookFrame {
                kind,
                u: data.get("u").and_then(serde_json::Value::as_u64).unwrap_or(0),
                timestamp_ms: v.get("ts").and_then(serde_json::Value::as_i64).unwrap_or(0),
                bids: parse_levels(data.get("b")),
                asks: parse_levels(data.get("a")),
            })
        }
    }
}

/// Fold one `orderbook.1` frame into `top`: the quote when the held top CHANGED and has a live level on each side, at
/// the frame's venue time (`0` when it states none: the pump stamps the receive time); `None` otherwise.
///
/// - The last `u` again is the venue's re-push of an unchanged book: nothing.
/// - A `snapshot` resets the top, a `u` that went back included (a `u` of 1 is a service restart's snapshot, which
///   the venue says overwrites the local book).
/// - A `delta` applies its levels: a size of 0 removes that side's level, an absent side is unchanged.
/// - A `delta` before any snapshot, or with a `u` that went back, is a gap: the top is dropped and the next snapshot
///   seeds it, as a `Resubscribe` book seeds from its stream's snapshot. No re-subscribe: level 1 is snapshot-only and
///   re-pushed within 3 s, so the next frame is that seed.
pub(crate) fn top_quote(top: &mut TopHeld, f: &BookFrame) -> Option<TickQuote> {
    if top.seeded && f.u == top.u {
        return None;
    }
    let before = (top.bid, top.ask);
    match f.kind {
        BookKind::Snapshot => {
            let live = |side: &[L2BookLevel]| side.first().copied().filter(|l| l.qty > 0.0);
            *top = TopHeld { seeded: true, u: f.u, bid: live(&f.bids), ask: live(&f.asks) };
        }
        BookKind::Delta if !top.seeded || f.u < top.u => {
            *top = TopHeld::default();
            return None;
        }
        BookKind::Delta => {
            apply_side(&mut top.bid, &f.bids);
            apply_side(&mut top.ask, &f.asks);
            top.u = f.u;
        }
    }
    if (top.bid, top.ask) == before {
        return None;
    }
    let (bid, ask) = (top.bid?, top.ask?);
    Some(TickQuote {
        timestamp: f.timestamp_ms,
        local_timestamp: 0,
        bid: bid.price,
        ask: ask.price,
        bid_size: bid.qty,
        ask_size: ask.qty,
        symbol: Symbol::default(),
    })
}

/// One side of a delta onto its held level: a live size sets it, a size of 0 at its price removes it.
fn apply_side(held: &mut Option<L2BookLevel>, side: &[L2BookLevel]) {
    for level in side {
        if level.qty > 0.0 {
            *held = Some(*level);
        } else if held.is_some_and(|h| h.price == level.price) {
            *held = None;
        }
    }
}

/// The `orderbook` topic of `depth` levels on the venue's name `wire`.
pub(crate) fn book_topic(depth: u32, wire: &str) -> String {
    format!("orderbook.{depth}.{wire}")
}

/// The book frame `text` when it is a WHOLE book (a `snapshot`, the frame a subscribe brings), with its venue time;
/// `None` for a delta or any other frame. A delta is told apart without a parse: only a snapshot names its type so.
pub(crate) fn whole_book(text: &str) -> Option<(DataClientBusSnapshot, i64)> {
    if !text.contains(r#""type":"snapshot""#) {
        return None;
    }
    match scan_frame(text, "") {
        Ok(FeedScan::Book(f)) if f.kind == BookKind::Snapshot => {
            Some(((f.u, f.bids, f.asks), f.timestamp_ms))
        }
        Ok(_) => None,
        Err(_) => crate::feed::tick::parse_orderbook_snapshot(text)
            .map(|snapshot| (snapshot, frame_ts_ms(text))),
    }
}

/// The venue time (epoch-ms) of a Bybit frame, its top-level `ts` (`0` if absent: the engine takes the receive time):
/// the `Value` fallback's, for a snapshot the typed scan declined.
fn frame_ts_ms(text: &str) -> i64 {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("ts").and_then(serde_json::Value::as_i64))
        .unwrap_or(0)
}

/// Fold one book frame into every grid's book (all on one sequence), judged on the first through the fixture-tested
/// `crate::feed::tick::route_frame` (the shared `L2Book::delta_decision` strict law: bybit's `u` steps by one): a delta
/// in sequence is `Updated` with the frame's venue time, a duplicate `Ignored`, and a dropped frame or a venue-restart
/// `u` regression a `Gap`, folded into none.
pub(crate) fn fold_books(text: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
    let Some((first, rest)) = books.split_first_mut() else {
        return WebsocketSessionDepthOperation::Ignored;
    };
    match crate::feed::tick::route_frame(text, "", first) {
        DataClientEvent::BookUpdated { timestamp_ms } => {
            for book in rest {
                crate::feed::tick::route_frame(text, "", book);
            }
            WebsocketSessionDepthOperation::Updated(timestamp_ms)
        }
        DataClientEvent::Resync => WebsocketSessionDepthOperation::Gap,
        _ => WebsocketSessionDepthOperation::Ignored,
    }
}
