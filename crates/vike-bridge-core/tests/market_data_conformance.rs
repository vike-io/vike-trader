//! Cross-bridge MARKET-DATA conformance — the market-data twin of `bridge_conformance.rs`: the
//! L2-book invariants each covered venue's REAL `market_data::route_frame` book normalizer must
//! uphold. ONE invariant table runs against every covered normalizer, and the roster gate below keeps
//! a NEW venue from escaping classification.
//!
//! ## The invariants under test (the rows of the table)
//! 1. **Monotonic seq** — book updates fold in the venue's seq order. A DeltaSync venue folds a
//!    contiguous delta and DROPS a stale/duplicate one (the book's `last_sequence` never regresses);
//!    a SnapshotFull venue's full-state frame advances `last_sequence` to the frame's ts and replaces
//!    the book.
//! 2. **Gap → resnapshot** — a seq GAP triggers a resync request (`DataClientEvent::Resync`), NOT a silent
//!    fold across the gap: the gapped delta is NOT applied and the book (best bid/ask + `last_sequence`)
//!    is left exactly as it was, so the pump re-seeds from a fresh snapshot rather than serving a
//!    corrupt book. DeltaSync venues only.
//! 3. **Derived-L1 consistency** — for a venue whose live pump DERIVES its L1 top-of-book from the
//!    L2 book (no dedicated book-ticker channel), that derived quote must equal the book's real
//!    best bid/ask; a one-sided book derives no quote.
//!
//! ## Book-sync models ([`BookModel`]) — why one invariant table needs two shapes
//! * **binance / aster** — `family::depth::route_frame`: a REST snapshot seeds `lastUpdateId`, then
//!   `@depth` DIFFS fold. ⚠ **TWO grammars, two rows** ([`DepthGrammar`]) — the spot stream's
//!   `U == previous u + 1` rule, and the USDⓈ-M futures stream's `pu` back-pointer, which the frame
//!   itself declares by carrying (or not carrying) that field. Either way a break is
//!   `DataClientEvent::Resync`. [`BookModel::DeltaSync`]. L1 rides a SEPARATE `@bookTicker` channel (not
//!   derived from the book), so invariant 3 is N/A.
//! * **bybit** — `market_data::route_frame`: `orderbook.50` snapshot then STRICT-seq (`u += 1`)
//!   deltas via `L2Book::delta_decision(Strict)`; a forward jump OR a `u` regression (venue
//!   restart) is [`L2BookDeltaDecision::Gap`] → `DataClientEvent::Resync`. [`BookModel::DeltaSync`]; removing its
//!   gap arm reddens `gap_triggers_resync_all_delta_sync_venues`. L1 rides a SEPARATE `orderbook.1`
//!   channel (a whole level-1 book every frame, read straight into the quote on the one market-data
//!   engine), so invariant 3 is N/A: no covered venue derives its L1 from this book today.
//! * **okx** — `market_data::route_frame`: the `books5` channel pushes a FULL top-5 snapshot every
//!   frame (`ts` as the seq), so there are no deltas to gap across. [`BookModel::SnapshotFull`];
//!   invariant 2 is N/A (recorded, not skipped). L1 rides a separate `bbo-tbt` channel, so
//!   invariant 3 is N/A. OKX's DEEP 400-level `books` channel (`parse_books_frame`, with
//!   `seqId`/`prevSeqId` gap-chaining) IS a DeltaSync shape, but its fold and gap decision live in
//!   `okx::feed::depth::fold_books`, a two-function seam distinct from `route_frame`;
//!   covering it needs a parse → decide → fold method on [`MarketDataBridge`].
//! * **deribit** — `market_data::route_frame`: the `book.{instrument}.100ms` channel opens with a
//!   `type:"snapshot"` frame (`change_id` as the anchor), then `type:"change"` frames chain on
//!   `prev_change_id == the previous frame's change_id`. [`BookModel::DeltaSync`], but its chain is
//!   neither binance's `U`/`u` span nor bybit's `+1` step: `change_id` is VENUE-GLOBAL and jumps
//!   arbitrarily between frames, so contiguity is the explicit back-pointer and a break is
//!   `DataClientEvent::Resync`. STALE IS JUDGED FIRST (`change_id <= last_sequence`), because a replayed frame's
//!   `prev_change_id` no longer matches the advanced anchor either and a chain-first reading would
//!   report a harmless duplicate as a gap. L1 rides a dedicated `quote.{instrument}` channel, so
//!   invariant 3 is N/A.
//!
//! ## The roster gate (`market_data_conformance_roster_is_exhaustive`)
//! COVERED and DEFERRED are checked EXHAUSTIVE against `vike_model::VENUES`: every roster venue is
//! classified exactly once — a `covered_bridges()` [`MarketDataBridge`] impl OR a `DEFERRED` row
//! with a non-empty reason — and every covered venue must also have a `MarketPump` market driver in
//! `vike_venues::venue_connection` (a venue must HAVE a live market feed to conform its book).
//!
//! ## Extending
//! A deferred venue becomes a drop-in [`MarketDataBridge`] impl the day its book decoder is lifted to
//! this `route_frame` shape; its `DEFERRED` row says what stands in the way. ⚠ A venue having a live
//! FEED is not the same as it having a BOOK (oanda, ig): read the row before promoting it.

// Several `check!` messages carry a bare literal (no interpolation), which `clippy::useless_format`
// flags under `-D warnings`; allowed crate-wide so the assertion macro stays one-armed.
#![allow(clippy::useless_format)]

use std::collections::HashSet;

use serde_json::{Value, json};

use vike_bridge_core::data_client::event::DataClientEvent;
use vike_marketdata::{L2Book, L2BookLevel};
use vike_venues::venue_connection::{VenueConnectionDriver, connection_for};
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;

/// What a covered venue's `route_frame` answer means to the book invariants: the ONE event vocabulary
/// every covered decoder answers in.
fn map_event(event: DataClientEvent) -> BookOutcome {
    match event {
        DataClientEvent::BookUpdated { .. } => BookOutcome::Applied,
        DataClientEvent::Resync => BookOutcome::Resync,
        DataClientEvent::Ignored => BookOutcome::NotApplied,
        DataClientEvent::Quote(_)
        | DataClientEvent::Trade(_)
        | DataClientEvent::Trades(_)
        | DataClientEvent::Bar(_)
        | DataClientEvent::Mark(_)
        | DataClientEvent::Funding(_)
        | DataClientEvent::InferredClose(_)
        | DataClientEvent::Book(_)
        | DataClientEvent::BookUpdate(_)
        | DataClientEvent::BarSeed(_)
        | DataClientEvent::BarFill(_)
        | DataClientEvent::Delay(..)
        | DataClientEvent::Status(..)
        | DataClientEvent::DepthSnapshot { .. } => BookOutcome::Other,
    }
}

// ===================================================================================================
// The venue extension point — implement this to add a venue to the invariant table.
// ===================================================================================================

/// How a venue's live L2 book stays in sync — selects which invariants apply (see the module doc's
/// "Book-sync models"). Orthogonal to the exec harness's `ExecutionKind`/`FillShape`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BookModel {
    /// A REST/WS snapshot seeds the book, then incremental deltas fold under a per-event seq rule
    /// and a seq gap triggers a resync (binance/aster `U`/`u`, bybit strict `u`). Invariants 1 & 2
    /// both apply.
    DeltaSync,
    /// Every frame is a full-book snapshot (okx `books5`, `ts` as the seq) — no deltas exist, so a
    /// gap is not expressible (invariant 2 is N/A); invariant 1 asserts the full-state advance.
    SnapshotFull,
}

/// Which seq a delta frame should carry, relative to the book's CURRENT `last_sequence` — lets the
/// shared scenario drive "in sequence" / "already seen" / "frames dropped" while each venue encodes
/// its own seq grammar (`U`/`u` span vs strict `u += 1`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SequenceIntent {
    /// the next in-sequence delta — MUST fold
    Contiguous,
    /// a duplicate/old delta (seq already reflected) — MUST drop, book untouched
    Stale,
    /// a delta that skips ahead of the next seq (frames were dropped) — MUST trigger resync
    Gapped,
}

/// The normalized outcome of routing ONE frame through a venue's real `route_frame`, mapped from
/// the `DataClientEvent` it answers ([`map_event`]) — so the shared scenario asserts against ONE
/// vocabulary.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BookOutcome {
    /// the delta/snapshot folded — the book was mutated
    Applied,
    /// dropped as stale/duplicate/ignored — the book was NOT mutated, and it is NOT a gap
    NotApplied,
    /// a seq gap — the consumer must resync; the delta was NOT folded
    Resync,
    /// a non-book frame (quote/trade/ack)
    Other,
}

/// A venue's plug-in for the shared invariant table: its book-sync model, how to SEED and fold
/// through its REAL `route_frame`, and (where applicable) how it derives L1 from the L2 book.
/// NOTHING else is venue-specific — the invariants and their assertions are shared.
trait MarketDataBridge {
    fn venue(&self) -> &'static str;

    /// What the matrix and a failure message CALL this row. Defaults to [`Self::venue`] and is
    /// overridden only where one venue speaks more than one wire GRAMMAR and each needs its own
    /// row — binance's spot vs USDⓈ-M depth streams. The roster gate keys on `venue()`, never on
    /// this, so several rows may share a venue without unbalancing the COVERED/DEFERRED partition.
    fn label(&self) -> &'static str {
        self.venue()
    }

    fn model(&self) -> BookModel;

    /// The book's price grid — the tick each venue's live feed uses in these tests. 0.1 keeps the
    /// round prices below on-grid (matching each venue's own `market_data` unit tests).
    fn tick_size(&self) -> f64 {
        0.1
    }

    /// Seed the book with an initial full snapshot at `seq`, exactly as the REAL feed does:
    /// binance seeds from a REST snapshot (a direct `L2Book::apply_snapshot` — its `@depth` stream
    /// carries only diffs, so there is no snapshot FRAME to route); bybit/okx receive their
    /// snapshot as a WS frame routed through `route_frame`. Returns the routed outcome (binance:
    /// `Applied` by construction).
    fn seed(
        &self,
        book: &mut L2Book,
        seq: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome;

    /// Fold a DELTA through the REAL `route_frame`, with a seq chosen by `intent` relative to the
    /// book's current `last_sequence`. DeltaSync venues only (SnapshotFull venues never call this — the
    /// scenario branches on [`BookModel`]), so the default is unreachable.
    fn delta(
        &self,
        _book: &mut L2Book,
        _intent: SequenceIntent,
        _bids: &[L2BookLevel],
        _asks: &[L2BookLevel],
    ) -> BookOutcome {
        unreachable!("{} is SnapshotFull — the scenario never routes a delta frame", self.venue())
    }

    /// (SnapshotFull) fold a fresh FULL snapshot at `seq` through `route_frame`. A DeltaSync venue
    /// never routes one, so the default is unreachable.
    fn snapshot(
        &self,
        _book: &mut L2Book,
        _sequence: u64,
        _bids: &[L2BookLevel],
        _asks: &[L2BookLevel],
    ) -> BookOutcome {
        unreachable!(
            "{} is DeltaSync — the scenario never routes a full-snapshot frame",
            self.venue()
        )
    }

    /// The venue's L1 top-of-book DERIVED FROM the L2 book — `(bid, bid_size, ask, ask_size)`.
    /// `Some` only for a venue whose live pump derives its quote from the book; `None` for a venue
    /// with a dedicated book-ticker/bbo/quote channel (binance/bybit/okx/deribit), whose L1 is not a
    /// function of this book. Default: not derived.
    fn derived_l1(&self, _book: &L2Book) -> Option<(f64, f64, f64, f64)> {
        None
    }
}

// --- helpers -------------------------------------------------------------------------------------

/// Format a wire level array (`[["px","qty"], …]`) — every covered venue encodes book levels as
/// arrays of DECIMAL STRINGS, parsed back via each `route_frame`'s `parse`/`.as_str()` path.
fn wire_levels(levels: &[L2BookLevel]) -> Value {
    Value::Array(
        levels
            .iter()
            .map(|&L2BookLevel { price: px, qty }| json!([format!("{px}"), format!("{qty}")]))
            .collect(),
    )
}

/// The same, but as OKX's 4-element `[px, sz, "0", "count"]` level shape (its `levels()` reads only
/// `[0]`/`[1]`, but the extra fields keep the frame wire-faithful).
fn okx_wire_levels(levels: &[L2BookLevel]) -> Value {
    Value::Array(
        levels
            .iter()
            .map(|&L2BookLevel { price: px, qty }| {
                json!([format!("{px}"), format!("{qty}"), "0", "1"])
            })
            .collect(),
    )
}

// ===================================================================================================
// Binance (family::depth — DeltaSync, U/u rule; L1 from a separate @bookTicker channel) ------------
// ===================================================================================================

/// Which of the family's TWO depth grammars a row drives.
///
/// `family::depth::apply_depth_event` reads the grammar off the FRAME: a `pu` (previous final
/// update id) field means the USDⓈ-M futures chain rule, its absence means the spot `U == previous u+1`
/// rule. A `Contiguous` fixture of `U = last + 1` with no `pu` is the SPOT shape, so a suite of only
/// those certifies the spot half twice and the futures half never.
#[derive(Clone, Copy)]
enum DepthGrammar {
    /// `stream.binance.com` — no `pu`; `U` is exactly the previous event's `u + 1`.
    Spot,
    /// `fstream.binance.com` (and BOTH aster planes) — carries `pu`; `U` runs far ahead of
    /// `previous.u + 1` on the real wire, so ONLY `pu` proves continuity.
    Futures,
}

struct Binance(DepthGrammar);
impl MarketDataBridge for Binance {
    fn venue(&self) -> &'static str {
        "binance"
    }
    fn label(&self) -> &'static str {
        match self.0 {
            DepthGrammar::Spot => "binance/spot",
            DepthGrammar::Futures => "binance/perp",
        }
    }
    fn model(&self) -> BookModel {
        BookModel::DeltaSync
    }
    fn seed(
        &self,
        book: &mut L2Book,
        seq: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        // Binance's book is seeded from the REST /depth snapshot (lastUpdateId), NOT a WS frame:
        // `@depth` carries diffs only. The DOM lane's and the recorder's book seed this way before routing, through the
        // market-data engine's REST seed (`vike_bridge_core::data_client::bus::seed`); the tick pump's book is the
        // `@depth20@100ms` snapshot stream, which seeds itself.
        book.apply_snapshot(seq, bids, asks);
        BookOutcome::Applied
    }
    fn delta(
        &self,
        book: &mut L2Book,
        intent: SequenceIntent,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        // Binance diffs carry a `U`(firstUpdateId)/`u`(finalUpdateId) SPAN, and — on the futures
        // grammar only — a `pu` back-pointer. apply_depth_event:
        //   final_u <= last_sequence                        → Stale (both grammars);
        //   `pu` present: pu == last_sequence || U <= last_sequence   → Apply, else Gap;
        //   `pu` absent:  U <= last_sequence + 1                 → Apply, else Gap.
        let last = book.last_sequence;
        let mut data = match intent {
            // ⚠ The two grammars must express "in sequence" DIFFERENTLY, or this row is a copy of
            // the other one. Spot's next event opens at `last + 1`; a futures event opens wherever
            // it likes and PROVES continuity with `pu` — so the futures fixture deliberately jumps
            // `U` a hundred ids ahead, the shape a spot-only reading misjudges as a gap.
            SequenceIntent::Contiguous => match self.0 {
                DepthGrammar::Spot => json!({"U": last + 1, "u": last + 3}),
                DepthGrammar::Futures => {
                    json!({"U": last + 100, "u": last + 200, "pu": last})
                }
            },
            // final_u <= last_sequence → already reflected. Same test on both grammars, so the futures
            // row still carries a `pu` (a real frame always does) to prove the Stale arm is
            // reached BEFORE the grammar split.
            SequenceIntent::Stale => match self.0 {
                DepthGrammar::Spot => json!({"U": last, "u": last}),
                DepthGrammar::Futures => {
                    json!({"U": last.saturating_sub(5), "u": last, "pu": last.saturating_sub(9)})
                }
            },
            // frames were dropped: spot's span skips the next seq; the futures span opens past the
            // anchor AND its `pu` names the event that vanished.
            SequenceIntent::Gapped => match self.0 {
                DepthGrammar::Spot => json!({"U": last + 5, "u": last + 10}),
                DepthGrammar::Futures => {
                    json!({"U": last + 50, "u": last + 90, "pu": last + 40})
                }
            },
        };
        let obj = data.as_object_mut().expect("the fixture is an object");
        obj.insert("b".into(), wire_levels(bids));
        obj.insert("a".into(), wire_levels(asks));
        let frame = json!({"stream": "btcusdt@depth", "data": data}).to_string();
        map_event(vike_binance::feed::tick::route_frame(&frame, "BTCUSDT", book))
    }
}

// ===================================================================================================
// Bybit (orderbook.50 — DeltaSync, strict u; L1 from a separate orderbook.1 channel) ---------------
// ===================================================================================================

struct Bybit;
impl Bybit {
    fn book_frame(
        message_type: &str,
        seq: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> String {
        json!({
            "topic": "orderbook.50.BTCUSDT", "type": message_type,
            "data": {"s": "BTCUSDT", "b": wire_levels(bids), "a": wire_levels(asks), "u": seq}
        })
        .to_string()
    }
}
impl MarketDataBridge for Bybit {
    fn venue(&self) -> &'static str {
        "bybit"
    }
    fn model(&self) -> BookModel {
        BookModel::DeltaSync
    }
    fn seed(
        &self,
        book: &mut L2Book,
        seq: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        // Bybit's snapshot IS a WS frame (`type:"snapshot"`), routed through the real normalizer.
        let frame = Self::book_frame("snapshot", seq, bids, asks);
        map_event(vike_bybit::feed::tick::route_frame(&frame, "BTCUSDT", book))
    }
    fn delta(
        &self,
        book: &mut L2Book,
        intent: SequenceIntent,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        // Bybit deltas increment `u` by exactly 1 (L2BookSequencePolicy::Strict): last+1 → Apply, == last →
        // Stale, anything else (forward jump here; a `u` regression is caught too) → Gap.
        let last = book.last_sequence;
        let seq = match intent {
            SequenceIntent::Contiguous => last + 1,
            SequenceIntent::Stale => last,
            SequenceIntent::Gapped => last + 5,
        };
        let frame = Self::book_frame("delta", seq, bids, asks);
        map_event(vike_bybit::feed::tick::route_frame(&frame, "BTCUSDT", book))
    }
}

// ===================================================================================================
// OKX (books5 — SnapshotFull, ts as seq; L1 from a separate bbo-tbt channel) ----------------------
// ===================================================================================================

struct Okx;
impl Okx {
    fn books5_frame(seq: u64, bids: &[L2BookLevel], asks: &[L2BookLevel]) -> String {
        json!({
            "arg": {"channel": "books5", "instId": "BTC-USDT-SWAP"},
            "data": [{"bids": okx_wire_levels(bids), "asks": okx_wire_levels(asks),
                      "ts": format!("{seq}")}]
        })
        .to_string()
    }
}
impl MarketDataBridge for Okx {
    fn venue(&self) -> &'static str {
        "okx"
    }
    fn model(&self) -> BookModel {
        BookModel::SnapshotFull
    }
    fn seed(
        &self,
        book: &mut L2Book,
        seq: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        self.snapshot(book, seq, bids, asks)
    }
    fn snapshot(
        &self,
        book: &mut L2Book,
        seq: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        let frame = Self::books5_frame(seq, bids, asks);
        map_event(vike_okx::feed::tick::route_frame(&frame, "BTC-USDT-SWAP", book))
    }
}

// ===================================================================================================
// Deribit (book.{instrument}.100ms — DeltaSync, prev_change_id CHAIN; L1 from a dedicated `quote`
// channel) --------------------------------------------------------------------------------------
// ===================================================================================================

/// The `change_id` JUMP one contiguous delta makes. `change_id` is VENUE-GLOBAL on Deribit, so the
/// step is arbitrary by design — naming it once is what lets `SequenceIntent::Stale` re-create that
/// exact frame as a replay (same id, the pre-apply anchor as its `prev_change_id`).
const CHANGE_ID_STEP: u64 = 37;

struct Deribit;
impl Deribit {
    /// A wire-faithful `book.*` frame. Deribit levels are `[action, price, amount]` triplets of
    /// JSON NUMBERS (not the decimal-string pairs binance/bybit/okx send), so this venue needs its
    /// own level encoder rather than the shared [`wire_levels`].
    fn levels(levels: &[L2BookLevel]) -> Value {
        Value::Array(
            levels.iter().map(|&L2BookLevel { price: px, qty }| json!(["new", px, qty])).collect(),
        )
    }
    fn frame(
        kind: &str,
        chain: Value,
        change_id: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> String {
        let mut data = json!({
            "type": kind, "timestamp": 1_700_000_000_000i64,
            "instrument_name": "BTC-PERPETUAL", "change_id": change_id,
            "bids": Self::levels(bids), "asks": Self::levels(asks),
        });
        if let Some(previous) = chain.as_u64() {
            data["prev_change_id"] = json!(previous);
        }
        json!({
            "jsonrpc": "2.0", "method": "subscription",
            "params": {"channel": "book.BTC-PERPETUAL.100ms", "data": data}
        })
        .to_string()
    }
}
impl MarketDataBridge for Deribit {
    fn venue(&self) -> &'static str {
        "deribit"
    }
    fn model(&self) -> BookModel {
        BookModel::DeltaSync
    }
    fn seed(
        &self,
        book: &mut L2Book,
        seq: u64,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        // Deribit's snapshot IS a WS frame (`type:"snapshot"`, the first frame of every session),
        // routed through the real normalizer — the bybit shape, not binance's REST seed.
        let frame = Self::frame("snapshot", Value::Null, seq, bids, asks);
        map_event(vike_deribit::feed::decode::route_frame(&frame, "BTC-PERPETUAL", book))
    }
    fn delta(
        &self,
        book: &mut L2Book,
        intent: SequenceIntent,
        bids: &[L2BookLevel],
        asks: &[L2BookLevel],
    ) -> BookOutcome {
        // Deribit chains on `prev_change_id == the previous frame's change_id`, NOT on a numeric
        // step: `change_id` is venue-global and JUMPS between frames, so a contiguous delta is
        // "chained prev, arbitrary forward id" and a gap is a prev that does not match the anchor.
        //
        // ⚠ STALE IS MODELLED AS A FAITHFUL REPLAY, and that is what makes this row GATE. A
        // replayed frame is the SAME bytes arriving twice, so its `prev_change_id` is the anchor
        // from BEFORE it was first applied — which no longer matches. Modelling it with a
        // *matching* prev leaves the venue's stale-vs-gap check ORDER untested: a decoder judging
        // the chain BEFORE staleness would pass every test here.
        let last = book.last_sequence;
        let (previous, change_id) = match intent {
            SequenceIntent::Contiguous => (json!(last), last + CHANGE_ID_STEP), // chained; id jump normal
            // the Contiguous frame above, arriving AGAIN: its prev is the pre-apply anchor.
            SequenceIntent::Stale => (json!(last.saturating_sub(CHANGE_ID_STEP)), last),
            SequenceIntent::Gapped => (json!(last + 4), last + 5), // prev != anchor → frames dropped
        };
        let frame = Self::frame("change", previous, change_id, bids, asks);
        map_event(vike_deribit::feed::decode::route_frame(&frame, "BTC-PERPETUAL", book))
    }
}

/// The venues COVERED by the harness. Extending: implement [`MarketDataBridge`] and add it here.
fn covered_bridges() -> Vec<Box<dyn MarketDataBridge>> {
    vec![
        Box::new(Binance(DepthGrammar::Spot)),
        // RED against an `apply_depth_event` that reads only the spot grammar (`Contiguous`
        // answers `Resync`); a second spot-shaped row would stay green through that defect.
        Box::new(Binance(DepthGrammar::Futures)),
        Box::new(Bybit),
        Box::new(Okx),
        Box::new(Deribit),
    ]
}

/// Venues explicitly DEFERRED — recorded, never faked, each with its reason.
/// `market_data_conformance_roster_is_exhaustive` asserts this set plus
/// `covered_bridges()` partitions `vike_model::VENUES` exactly once. Each becomes a
/// [`MarketDataBridge`] impl when its book decoder is lifted to this `route_frame` seam.
const DEFERRED: &[(&str, &str)] = &[
    (
        "aster",
        "market-data feed forks binance verbatim — `vike_aster::feed::tick` drives `vike_binance::family::feed::tick::{route_frame, DataClientEvent}`; the shared DeltaSync normalizer + its gap arm are exercised through the two `binance` rows (a dedicated aster row would re-run byte-identical asserts; the connection table gives both one market row for the same reason). ⚠ Aster speaks the FUTURES grammar on BOTH planes — measured 2026-09-10 from the CI box, 100 frames each: fstream 100/100 carry `pu` with `U == prev.u + 1` on 0/99, and sstream ALSO 100/100 carry `pu` with `U == prev.u + 1` on only 18/99 — so the `binance/perp` row, not the `binance/spot` one, is the row that covers aster's spot lane. That is a property of the WIRE and the shared normalizer reads it off the frame, which is why this deferral still holds",
    ),
    (
        "hyperliquid",
        "l2Book market feed (a `MarketPump` market lane) decodes via `vike_hyperliquid` market_feed's own bbo/l2Book normalizer, not this `route_frame` seam — a drop-in row once that book decoder is lifted to the shared shape",
    ),
    (
        "polymarket",
        "book feed is behind the `polymarket` crate feature (default build is empty) and uses a feed-LOCAL seq convention (the feed derives the contiguous seq itself; L2BookSequencePolicy::Strict on the recorded L2BookUpdate chain) + derives L1 from the book — a distinct row when the feature lane is wired (see the design note)",
    ),
    (
        "oanda",
        "HAS a live feed since the split-plane adapter (a `MarketPump` market lane, its pricing stream read as lines: `vike_oanda::feed`) — but it serves QUOTES and BARS, never an L2 book: the pricing stream's `bids`/`asks` are an UNSEQUENCED top-of-book ladder (no seq id, no delta grammar, every frame a full snapshot of the top), so all three invariants here are inexpressible — monotonic-seq and gap->resync have no seq to fold, and derived-L1 asserts a quote derived FROM an L2 book this venue has none of. The quote path is covered instead by `vike_oanda::feed::decode`'s decoder fixtures + `market_feed`'s heartbeat/freshness tests. This row goes away only if OANDA ever publishes a sequenced depth lane",
    ),
    (
        "ig",
        "HAS a live market feed since the Lightstreamer market lane landed (a `MarketPump` market lane, `vike_ig::feed`) — but it serves L1 `PRICE:{accountId}:{epic}` top-of-ladder bid/ask + `CHART:` candles and NO L2 ladder at all, so there is no book for these three book invariants to hold on and no `route_frame` normalizer to drive. NOT a wiring gap: IG is a DEALER venue publishing its own two-sided price, so the deferral is structural and closes only if IG ever publishes depth (same pump-but-deferred shape as hyperliquid, for a different reason — that one HAS a book, on a different seam)",
    ),
    (
        "alpaca",
        "one multiplexed data WS per stream, its lanes on the shared market pump (a `MarketPump` market lane, `vike_alpaca::feed`), delivers bars/quotes/trades — no L2 depth book on this seam",
    ),
    (
        "ctrader",
        "protobuf-over-TCP trendbars/spots on the shared session actor (a `NativeSession` market lane) — no JSON `route_frame` book normalizer",
    ),
    (
        "ibkr",
        "ibapi socket callbacks deliver bars/ticks (a `NativeSession` market lane) — no L2 depth book on this seam",
    ),
    (
        "fxcm",
        "quotes only: its price stream polls the Offers table over its ForexConnect session (`vike_fxcm::feed`, a `Poll` row of the one market-data engine since decision 0333's step 7), with no L2 book and no `route_frame` normalizer for these three invariants to hold on. STRUCTURAL: a dealer's top-of-book quote has no depth ladder to conform. ⚠ NOT a feature-gate story — this row used to say the crate was a feature-gated stub by default and that was wrong twice over (the module tree always compiles, and `--features fxcm` would not add a book either). Its EXEC twin in bridge_conformance.rs said the same thing and was deferring a venue whose mapper was compiled in every build; when it moved to COVERED this row's wording had to go with it, because the shared falsehood was the only thing they had in common",
    ),
    (
        "dukascopy",
        "keyless .bi5 tick HISTORY plus the JForex sidecar's `QuoteBus` ticks (a `NativeSession` market lane since E16); no L2 book",
    ),
    // vike:new-venue:row (
    // vike:new-venue:row     "{venue}",
    // vike:new-venue:row     "TODO(new-venue: {venue}): a fresh bridge has no live L2 book normalizer (its connection row's market driver is `No`), which is why DEFERRED is the honest default. Replace this text with the REAL reason, and delete the row entirely once a route_frame seam exists.",
    // vike:new-venue:row ),
];

// ===================================================================================================
// Invariants — shared bodies returning Ok(Pass | NotApplicable) / Err(reason) per (venue × row).
// ===================================================================================================

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Invariant {
    MonotonicSequence,
    GapResync,
    DerivedL1,
}

impl Invariant {
    const ALL: [Invariant; 3] =
        [Invariant::MonotonicSequence, Invariant::GapResync, Invariant::DerivedL1];
    fn label(self) -> &'static str {
        match self {
            Invariant::MonotonicSequence => "monotonic-seq",
            Invariant::GapResync => "gap->resync",
            Invariant::DerivedL1 => "derived-L1",
        }
    }
}

/// One (venue × invariant) cell outcome. `NotApplicable` records WHY a venue's book model makes an
/// invariant meaningless (printed in the matrix), distinct from a
/// real `Err` violation.
enum Cell {
    Pass,
    NotApplicable(&'static str),
}

/// A per-check assertion that records the failure reason rather than unwinding (mirrors
/// `bridge_conformance.rs`). `if/else` guard (not `if !cond`) so a float compare in `$cond` never
/// trips `clippy::neg_cmp_op_on_partial_ord`.
macro_rules! check {
    ($cond:expr, $($arg:tt)*) => {
        if $cond {} else { return Err(format!($($arg)*)); }
    };
}

fn run_cell(b: &dyn MarketDataBridge, invariant: Invariant) -> Result<Cell, String> {
    match invariant {
        Invariant::MonotonicSequence => invariant_monotonic_sequence(b),
        Invariant::GapResync => invariant_gap_resync(b),
        Invariant::DerivedL1 => invariant_derived_l1(b),
    }
}

/// The seed levels every scenario starts from — two-sided, on the 0.1 tick grid, integer quantities
/// (quantities round-trip exactly; each venue's own `market_data` tests use the same round prices).
const SEED_BIDS: &[L2BookLevel] = &[L2BookLevel::new(60000.0, 5.0), L2BookLevel::new(59999.0, 2.0)];
const SEED_ASKS: &[L2BookLevel] = &[L2BookLevel::new(60001.0, 4.0)];

/// (1) Monotonic seq — the book folds in seq order and never regresses.
fn invariant_monotonic_sequence(b: &dyn MarketDataBridge) -> Result<Cell, String> {
    let mut book = L2Book::new(b.tick_size());
    check!(
        b.seed(&mut book, 100, SEED_BIDS, SEED_ASKS) == BookOutcome::Applied,
        "seed did not apply"
    );
    check!(book.last_sequence == 100, "seed seq expected 100, got {}", book.last_sequence);
    let L2BookLevel { qty: seed_bid_qty, .. } =
        book.best_bid().ok_or("seed produced no best bid")?;
    check!((seed_bid_qty - 5.0).abs() < 1e-9, "seed best-bid qty {seed_bid_qty} != 5.0");

    match b.model() {
        BookModel::DeltaSync => {
            // A contiguous delta updating the best bid qty 5 → 8 MUST fold and advance the seq.
            let out = b.delta(
                &mut book,
                SequenceIntent::Contiguous,
                &[L2BookLevel::new(60000.0, 8.0)],
                &[],
            );
            check!(out == BookOutcome::Applied, "contiguous delta expected Applied, got {out:?}");
            let advanced = book.last_sequence;
            check!(advanced > 100, "contiguous delta did not advance seq ({advanced} <= 100)");
            let L2BookLevel { qty: q, .. } =
                book.best_bid().ok_or("no best bid after contiguous delta")?;
            check!((q - 8.0).abs() < 1e-9, "contiguous delta best-bid qty {q} != 8.0");

            // A stale/duplicate delta MUST drop and leave both the book AND the seq anchor intact.
            let out =
                b.delta(&mut book, SequenceIntent::Stale, &[L2BookLevel::new(60000.0, 999.0)], &[]);
            check!(out == BookOutcome::NotApplied, "stale delta expected NotApplied, got {out:?}");
            check!(book.last_sequence == advanced, "stale delta moved the seq anchor");
            let L2BookLevel { qty: q, .. } =
                book.best_bid().ok_or("no best bid after stale delta")?;
            check!((q - 8.0).abs() < 1e-9, "stale delta wrongly folded (best-bid qty {q} != 8.0)");
        }
        BookModel::SnapshotFull => {
            // A fresh full snapshot at a higher ts replaces the book and advances the seq to it.
            let out = b.snapshot(
                &mut book,
                200,
                &[L2BookLevel::new(60000.0, 8.0)],
                &[L2BookLevel::new(60001.0, 4.0)],
            );
            check!(out == BookOutcome::Applied, "full snapshot expected Applied, got {out:?}");
            check!(
                book.last_sequence == 200,
                "full snapshot seq expected 200, got {}",
                book.last_sequence
            );
            let L2BookLevel { qty: q, .. } =
                book.best_bid().ok_or("no best bid after full snapshot")?;
            check!((q - 8.0).abs() < 1e-9, "full snapshot best-bid qty {q} != 8.0");
        }
    }
    Ok(Cell::Pass)
}

/// (2) Gap → resnapshot — a seq gap triggers a resync and does NOT corrupt the book.
fn invariant_gap_resync(b: &dyn MarketDataBridge) -> Result<Cell, String> {
    match b.model() {
        BookModel::SnapshotFull => Ok(Cell::NotApplicable(
            "full-snapshot feed — every frame is authoritative full state; there are no deltas to \
             gap across (okx `books5`, ts as seq)",
        )),
        BookModel::DeltaSync => {
            let mut book = L2Book::new(b.tick_size());
            b.seed(&mut book, 100, SEED_BIDS, SEED_ASKS);
            let L2BookLevel { price: bid_px_before, qty: bid_qty_before } =
                book.best_bid().ok_or("seed produced no best bid")?;
            let L2BookLevel { price: ask_px_before, .. } =
                book.best_ask().ok_or("seed produced no best ask")?;

            // A gapped delta (frames dropped) MUST answer Resync and NOT fold — the book (best
            // bid/ask AND the seq anchor) is left exactly as the snapshot seeded it, so the pump
            // re-seeds rather than serving a book corrupted across the missed frames.
            let out = b.delta(
                &mut book,
                SequenceIntent::Gapped,
                &[L2BookLevel::new(60000.0, 999.0)],
                &[],
            );
            check!(out == BookOutcome::Resync, "gapped delta expected Resync, got {out:?}");
            check!(
                book.last_sequence == 100,
                "gapped delta moved the seq anchor to {}",
                book.last_sequence
            );
            let L2BookLevel { price: bid_price, qty: bid_quantity } =
                book.best_bid().ok_or("gap dropped the best bid")?;
            check!(
                bid_price == bid_px_before && (bid_quantity - bid_qty_before).abs() < 1e-9,
                "gapped delta corrupted the best bid: ({bid_price}, {bid_quantity}) != \
                 ({bid_px_before}, {bid_qty_before})"
            );
            let L2BookLevel { price: ask_price, .. } =
                book.best_ask().ok_or("gap dropped the best ask")?;
            check!(ask_price == ask_px_before, "gapped delta moved the best ask");

            // And the resync path re-anchors cleanly: a fresh snapshot at a new seq rebuilds.
            let out = b.seed(
                &mut book,
                300,
                &[L2BookLevel::new(60000.5, 3.0)],
                &[L2BookLevel::new(60001.0, 4.0)],
            );
            check!(out == BookOutcome::Applied, "post-gap re-seed did not apply");
            check!(
                book.last_sequence == 300,
                "post-gap re-seed seq expected 300, got {}",
                book.last_sequence
            );
            Ok(Cell::Pass)
        }
    }
}

/// (3) Derived-L1 consistency — a book-derived L1 quote equals the book's real best bid/ask.
fn invariant_derived_l1(b: &dyn MarketDataBridge) -> Result<Cell, String> {
    let mut book = L2Book::new(b.tick_size());
    b.seed(&mut book, 100, SEED_BIDS, SEED_ASKS);
    let Some((bid, bid_sz, ask, ask_sz)) = b.derived_l1(&book) else {
        return Ok(Cell::NotApplicable(
            "L1 top-of-book comes from a dedicated book-ticker/bbo channel, not derived from this \
             L2 book (binance `@bookTicker`, bybit `orderbook.1`, okx `bbo-tbt`, deribit `quote.{instrument}`)",
        ));
    };
    let L2BookLevel { price: bb, qty: bbq } = book.best_bid().ok_or("seed produced no best bid")?;
    let L2BookLevel { price: ba, qty: baq } = book.best_ask().ok_or("seed produced no best ask")?;
    check!(bid == bb, "derived L1 bid {bid} != book best bid {bb}");
    check!((bid_sz - bbq).abs() < 1e-9, "derived L1 bid size {bid_sz} != book best-bid qty {bbq}");
    check!(ask == ba, "derived L1 ask {ask} != book best ask {ba}");
    check!((ask_sz - baq).abs() < 1e-9, "derived L1 ask size {ask_sz} != book best-ask qty {baq}");

    // A one-sided book derives NO quote (no crossed/half top-of-book leaks out).
    let mut one_sided = L2Book::new(b.tick_size());
    b.seed(&mut one_sided, 100, SEED_BIDS, &[]);
    check!(
        b.derived_l1(&one_sided).is_none(),
        "a one-sided book must derive no L1 quote, but one was produced"
    );
    Ok(Cell::Pass)
}

// ===================================================================================================
// The tests: one per invariant (granular signal) + the coverage matrix + the roster gate.
// ===================================================================================================

/// Run one invariant across every covered venue, failing with the offending venue named. A
/// `NotApplicable` cell is a PASS for the roster (the invariant is meaningless for that book model,
/// recorded with a reason) — only an `Err` fails the suite.
fn assert_invariant_all(invariant: Invariant) {
    for b in covered_bridges() {
        if let Err(why) = run_cell(&*b, invariant) {
            panic!("[{} × {}] {why}", b.label(), invariant.label());
        }
    }
}

#[test]
fn monotonic_sequence_all_covered_venues() {
    assert_invariant_all(Invariant::MonotonicSequence);
}

#[test]
fn gap_triggers_resync_all_delta_sync_venues() {
    assert_invariant_all(Invariant::GapResync);
}

#[test]
fn derived_l1_matches_book_top() {
    assert_invariant_all(Invariant::DerivedL1);
}

/// The honest coverage matrix: runs the FULL venue × invariant grid, prints it (visible under
/// `--nocapture`), and asserts no COVERED cell violated its invariant. `N/A` cells print their
/// reason; DEFERRED venues print theirs — so what is NOT exercised is explicit.
#[test]
fn coverage_matrix() {
    let bridges = covered_bridges();
    let mut out = String::new();
    out.push_str("\n=== cross-bridge MARKET-DATA conformance coverage (testing-arch §3.4) ===\n\n");

    out.push_str(&format!("{:<14}", "lane"));
    for invariant in Invariant::ALL {
        out.push_str(&format!(" | {:<14}", invariant.label()));
    }
    out.push('\n');
    out.push_str(&"-".repeat(14 + Invariant::ALL.len() * 17));
    out.push('\n');

    let mut failures: Vec<String> = Vec::new();
    for b in &bridges {
        out.push_str(&format!("{:<14}", b.label()));
        for invariant in Invariant::ALL {
            let cell = match run_cell(&**b, invariant) {
                Ok(Cell::Pass) => "PASS".to_string(),
                Ok(Cell::NotApplicable(_)) => "N/A".to_string(),
                Err(why) => {
                    failures.push(format!("[{} × {}] {why}", b.label(), invariant.label()));
                    "FAIL".to_string()
                }
            };
            out.push_str(&format!(" | {cell:<14}"));
        }
        out.push_str(&format!("  ({:?})\n", b.model()));
    }

    // The N/A reasons, printed once per (venue, invariant) so the matrix documents the gaps.
    out.push_str("\nN/A cells (recorded — the book model makes the invariant meaningless):\n");
    for b in &bridges {
        for invariant in Invariant::ALL {
            if let Ok(Cell::NotApplicable(why)) = run_cell(&**b, invariant) {
                out.push_str(&format!("  - {:<14} {:<14} {why}\n", b.label(), invariant.label()));
            }
        }
    }

    out.push_str("\nDEFERRED venues (no MarketDataBridge yet — drop-in impl to add):\n");
    for (venue, reason) in DEFERRED {
        out.push_str(&format!("  - {venue:<11} {reason}\n"));
    }

    out.push_str(&format!(
        "\nCovered: {} lane(s) × {} invariant(s). Deferred: {} venue(s).\n",
        bridges.len(),
        Invariant::ALL.len(),
        DEFERRED.len(),
    ));

    println!("{out}");
    assert!(failures.is_empty(), "market-data conformance cells failed:\n{}", failures.join("\n"));
}

/// The roster gate: every venue in the canonical `vike_model::VENUES` roster MUST be classified
/// exactly once — a COVERED `covered_bridges()` [`MarketDataBridge`] impl OR a DEFERRED row with a
/// NON-EMPTY reason — and every COVERED venue must have a `MarketPump` market driver in
/// `vike_venues::venue_connection` (a venue must HAVE a live market feed to conform its book). A new bridge crate lands a `VENUES`
/// entry; this test then fails until it is wired or deferred-with-reason, so no venue silently
/// escapes the market-data harness.
#[test]
fn market_data_conformance_roster_is_exhaustive() {
    let covered: HashSet<&str> = covered_bridges().iter().map(|b| b.venue()).collect();
    let deferred: HashSet<&str> = DEFERRED.iter().map(|(v, _)| *v).collect();

    for (venue, reason) in DEFERRED {
        assert!(!reason.trim().is_empty(), "deferred venue {venue} must carry a non-empty reason");
    }
    assert_eq!(deferred.len(), DEFERRED.len(), "duplicate venue id in DEFERRED");
    assert!(
        covered.is_disjoint(&deferred),
        "a venue is both COVERED and DEFERRED: {:?}",
        covered.intersection(&deferred).collect::<Vec<_>>()
    );
    assert_eq!(
        covered.len() + deferred.len(),
        vike_model::VENUES.len(),
        "COVERED + DEFERRED must partition vike_model::VENUES exactly once \
         (covered={covered:?}, deferred={deferred:?})"
    );

    for &v in vike_model::VENUES {
        let is_covered = covered.contains(v);
        let is_deferred = deferred.contains(v);
        assert!(
            is_covered ^ is_deferred,
            "roster venue {v:?} must be classified exactly once: a covered_bridges() \
             MarketDataBridge impl OR a DEFERRED row with a reason (covered={is_covered}, \
             deferred={is_deferred})"
        );
        // Cross-check: a COVERED venue must have a live market feed (a `MarketPump` lane) to conform.
        if is_covered {
            for market in [VenueRateLimitsMarket::Spot, VenueRateLimitsMarket::Perp] {
                let driver = connection_for(v, market).market.driver;
                assert_eq!(
                    driver,
                    VenueConnectionDriver::MarketPump,
                    "covered venue {v:?} {market:?} must have a `MarketPump` market driver in its \
                     `vike_venues::venue_connection` row (it needs a live market feed to conform)"
                );
            }
        }
    }
}
