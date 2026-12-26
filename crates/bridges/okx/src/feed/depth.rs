//! OKX's books on the one market-data engine (`crate::feed::bus`'s `OkxBus`): the two book channels and their fold.
//! Neither seeds by REST: the engine seeds a book from the whole-book frame its subscribe brings ([`whole_book`]) and
//! folds every update into each grid's book ([`fold_books`]).
//!
//! - **The DOM** (`subscribe_depth`) holds [`DOM_CHANNEL`] (`books`, 400 levels a side, published [`DEPTH_LEVELS`]): an
//!   `action:"snapshot"` frame, then `action:"update"`s chained by `prevSeqId` (a break is a gap, re-seeded in place).
//! - **The tick pump** holds [`PUMP_CHANNEL`] (`books5`): a WHOLE top-5 book every push, so every frame rebuilds the
//!   book, there is no sequence to break and no timed re-seed (`crate::feed::bus`'s `OkxBus::timed_reseed`).
//!
//! The four depth timings are this venue's `depth` block in `crates/vike-venues/src/venue_timings.rs` (`OKX`), which
//! carries each value and its reason (decision 0160): the 30 s dead-transport watchdog (well above the 15 s keepalive
//! cadence, so a quiet book kept alive by ping/pong never false-trips), the 120 s freshness limit (measured 2026-07-11:
//! the thinnest actively-traded pairs gapped 44–47 s), the 3 s backoff, and the 300 s timed re-seed. That re-seed is
//! the ONLY backstop for a dropped or mis-applied `update` that does not break the `prevSeqId` chain: OKX deprecated
//! the CRC32 `checksum` on 2026-06-23 (fixed to `0`; a public-WS census on 2026-10-10 saw `0` on every one of 869
//! `books` frames), so every re-seed interval the engine re-subscribes `books` ON THE SAME SOCKET and the fresh WS
//! snapshot rebuilds the book, with no reconnect and no transport gap; a connection's re-seeds of one window go out
//! together, batched (the row's `reseed_window` and `args_per_op`: okx allows 480 subscribe operations an hour per
//! connection).

use serde_json::Value;
use vike_bridge_core::data_client::bus::seed::DataClientBusSnapshot;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_marketdata::L2Book;

use crate::feed::tick::{BooksFrame, books5_levels, parse_books_frame};

/// Levels per side published to the DOM (OKX `books` carries 400).
pub(crate) const DEPTH_LEVELS: usize = 400;

/// The DOM's book channel: 400 levels, a snapshot then updates.
pub(crate) const DOM_CHANNEL: &str = "books";

/// The tick pump's book channel: a whole top-5 book every push.
pub(crate) const PUMP_CHANNEL: &str = "books5";

/// The head of a frame, where its `arg` and its `action` sit: what a diff is told apart by, without a parse.
fn head(text: &str) -> &str {
    text.get(..text.len().min(128)).unwrap_or(text)
}

/// The book frame `text` when it is a WHOLE book, with its venue time (`0` for `books5`, whose rebuilds were clocked
/// on receive): every `books5` push, or a `books` `snapshot`; `None` for an update or any other frame.
pub(crate) fn whole_book(text: &str) -> Option<(DataClientBusSnapshot, i64)> {
    let head = head(text);
    if head.contains(r#""channel":"books5""#) {
        let v: Value = serde_json::from_str(text).ok()?;
        let row = v.get("data").and_then(Value::as_array).and_then(|d| d.first())?;
        return Some((books5_levels(row), 0));
    }
    if !head.contains(r#""action":"snapshot""#) {
        return None;
    }
    match parse_books_frame(text) {
        BooksFrame::Snapshot { seq, timestamp_ms, bids, asks } => {
            Some(((seq, bids, asks), timestamp_ms))
        }
        BooksFrame::Update { .. } | BooksFrame::Other => None,
    }
}

/// Fold ONE OKX `books` frame into every grid's book (all on one sequence), parsed ONCE ([`parse_books_frame`]) and
/// judged on the first: an `update` whose `prevSeqId` names a sequence the book never folded is a gap (folded into
/// none: the engine re-seeds that book in place), a stale one (`seqId` not past the book's) is ignored, and one in
/// sequence folds into each with the frame's venue time. The frame's `checksum` is never read: OKX fixed it to `0` on
/// 2026-06-23 (the module doc).
pub(crate) fn fold_books(text: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
    match parse_books_frame(text) {
        BooksFrame::Update { seq, previous_sequence, timestamp_ms, bids, asks } => {
            let Some((first, rest)) = books.split_first_mut() else {
                return WebsocketSessionDepthOperation::Ignored;
            };
            if previous_sequence != 0 && previous_sequence != first.last_sequence {
                return WebsocketSessionDepthOperation::Gap;
            }
            if !first.apply_delta(seq, &bids, &asks) {
                return WebsocketSessionDepthOperation::Ignored;
            }
            for book in rest {
                book.apply_delta(seq, &bids, &asks);
            }
            WebsocketSessionDepthOperation::Updated(timestamp_ms)
        }
        BooksFrame::Snapshot { seq, timestamp_ms, bids, asks } => {
            for book in books.iter_mut() {
                book.apply_snapshot(seq, &bids, &asks);
            }
            WebsocketSessionDepthOperation::Updated(timestamp_ms)
        }
        BooksFrame::Other => WebsocketSessionDepthOperation::Ignored,
    }
}
