//! What a token's book says beside itself, and the quotes stream's own book: the decoder state of one engine stream.
//!
//! - **The record** ([`BookRecord`], a book stream's state): one `Snapshot` per `book` frame and one `Delta` per
//!   `price_change` frame, each with the frame's RAW wire levels, a whole-book `Snapshot` anchor (the folded book's
//!   levels) every [`ANCHOR_EVERY_DELTAS`] deltas, and a re-grid `Snapshot` at a `tick_size_change` that moved the
//!   book. Every record's `sequence` is the stream's own counter plus 1, contiguous across reconnects (Polymarket's
//!   frames carry no sequence a record could keep). Each frame's records come BEFORE its derived quote (the recorder's
//!   replay tie-break, Book < Quote). This is the L2 archive.
//! - **The derived quote**: the folded book's top, said only when it changed (`last_top`); the `book` frame a
//!   subscribe brings ([`super::frames::SEED_MARK`]) says it again whatever it was, as each new session did before
//!   the engine.
//! - **The quotes stream's book** ([`TopBook`]): the same fold and quote rule on a book of its own, on
//!   [`QUOTE_GRID`], Polymarket's finest tick, which holds every price the venue can state exactly; it publishes no
//!   book, so it needs no market's tick.

use serde_json::Value;
use vike_bridge_core::data_client::event::{DataClientBookUpdate, DataClientEvent};
use vike_marketdata::{L2Book, L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol, TickQuote};
use vike_model::now_ms;

use super::decode::{LevelChange, MarketUpdate, decode_market, frame_ts};
use super::frames::SEED_MARK;

/// Synthetic-anchor cadence: after this many deltas since the last snapshot, the record says the whole folded book, so a
/// replay never seeks further back than this to re-anchor. A venue snapshot resets the count.
pub(super) const ANCHOR_EVERY_DELTAS: u64 = 512;

/// The quotes stream's grid: Polymarket's finest tick (its ticks are 0.1, 0.01, 0.001 and 0.0001: the CLOB clients'
/// rounding table), so every price the venue states sits on it exactly.
pub(super) const QUOTE_GRID: f64 = 0.0001;

/// The one event a split frame holds (one token's: `super::frames`), read once.
pub(super) fn update_of(v: &Value) -> Option<MarketUpdate> {
    decode_market(v).into_iter().next()
}

/// A `price_change`'s levels, bids then asks, as the wire states them.
pub(super) fn levels(changes: &[LevelChange]) -> (Vec<L2BookLevel>, Vec<L2BookLevel>) {
    let side = |bid: bool| {
        changes
            .iter()
            .filter(|c| c.is_bid == bid)
            .map(|c| L2BookLevel { price: c.price, qty: c.size })
            .collect()
    };
    (side(true), side(false))
}

/// Move `book` onto `tick`, its levels kept (a coarser tick merges what it must, as the venue's own grid does).
pub(super) fn regrid(book: &mut L2Book, tick: f64) {
    let (bids, asks) = book.top_n(usize::MAX);
    let mut moved = L2Book::new(tick);
    moved.apply_snapshot(book.last_sequence, &bids, &asks);
    *book = moved;
}

/// The derived quote of `book` at `ts` when its top differs from `last_top` (both sides present), which it becomes.
fn derived_quote(
    book: &L2Book,
    last_top: &mut Option<(f64, f64, f64, f64)>,
    ts: i64,
) -> Option<TickQuote> {
    let (L2BookLevel { price: bid, qty: bid_size }, L2BookLevel { price: ask, qty: ask_size }) =
        (book.best_bid()?, book.best_ask()?);
    let top = (bid, ask, bid_size, ask_size);
    if *last_top == Some(top) {
        return None;
    }
    *last_top = Some(top);
    Some(TickQuote {
        timestamp: ts,
        local_timestamp: now_ms(),
        bid,
        ask,
        bid_size,
        ask_size,
        symbol: Symbol::default(),
    })
}

/// A book stream's record state (the module doc).
#[derive(Default)]
pub(super) struct BookRecord {
    /// The last record's sequence.
    seq: u64,
    /// Deltas since the last snapshot.
    deltas: u64,
    last_top: Option<(f64, f64, f64, f64)>,
}

impl BookRecord {
    /// What the applied frame `v` says beside `book` (the engine's book, folded): its records, then its quote.
    pub(super) fn frame(&mut self, v: &Value, book: &L2Book, out: &mut dyn FnMut(DataClientEvent)) {
        let ts = frame_ts(v).unwrap_or_else(now_ms);
        let tick_size = book.tick_size;
        let mut record = |seq: u64, kind, bids, asks| {
            let update = L2BookUpdate {
                timestamp: ts,
                local_timestamp: now_ms(),
                sequence: seq,
                kind,
                tick_size,
                bids,
                asks,
                symbol: Symbol::default(),
            };
            out(DataClientEvent::BookUpdate(DataClientBookUpdate(update)));
        };
        match update_of(v) {
            Some(MarketUpdate::Book { book: wire, .. }) => {
                if v.get(SEED_MARK).is_some() {
                    self.last_top = None;
                }
                self.seq += 1;
                self.deltas = 0;
                record(self.seq, L2BookUpdateKind::Snapshot, wire.bids, wire.asks);
            }
            Some(MarketUpdate::PriceChange { changes, .. }) => {
                let (bids, asks) = levels(&changes);
                self.seq += 1;
                record(self.seq, L2BookUpdateKind::Delta, bids, asks);
                self.deltas += 1;
                if self.deltas >= ANCHOR_EVERY_DELTAS {
                    // The anchor is its own event in the chain: every record's sequence is the last one's plus 1.
                    self.deltas = 0;
                    self.seq += 1;
                    let (bids, asks) = book.top_n(usize::MAX);
                    record(self.seq, L2BookUpdateKind::Snapshot, bids, asks);
                }
            }
            Some(MarketUpdate::TickSize { .. }) => {
                // The book moved onto the venue's new grid: every record from here carries it.
                self.seq += 1;
                self.deltas = 0;
                let (bids, asks) = book.top_n(usize::MAX);
                record(self.seq, L2BookUpdateKind::Snapshot, bids, asks);
            }
            _ => return,
        }
        if let Some(quote) = derived_quote(book, &mut self.last_top, ts) {
            out(DataClientEvent::Quote(quote));
        }
    }
}

/// The quotes stream's own book and quote state (the module doc).
#[derive(Default)]
pub(super) struct TopBook {
    book: Option<L2Book>,
    last_top: Option<(f64, f64, f64, f64)>,
}

impl TopBook {
    /// Fold the frame `v` into the stream's book and say its derived quote. A diff before the first `book` frame has
    /// nothing to fold into and says nothing.
    pub(super) fn frame(&mut self, v: &Value, out: &mut dyn FnMut(DataClientEvent, u64)) {
        let ts = frame_ts(v).unwrap_or_else(now_ms);
        match update_of(v) {
            Some(MarketUpdate::Book { book: wire, .. }) => {
                if v.get(SEED_MARK).is_some() {
                    self.last_top = None;
                }
                let book = self.book.get_or_insert_with(|| L2Book::new(QUOTE_GRID));
                book.apply_snapshot(book.last_sequence + 1, &wire.bids, &wire.asks);
            }
            Some(MarketUpdate::PriceChange { changes, .. }) => {
                let Some(book) = self.book.as_mut() else { return };
                let (bids, asks) = levels(&changes);
                book.apply_delta(book.last_sequence + 1, &bids, &asks);
            }
            _ => return,
        }
        if let Some(book) = self.book.as_ref()
            && let Some(quote) = derived_quote(book, &mut self.last_top, ts)
        {
            out(DataClientEvent::Quote(quote), 0);
        }
    }
}
