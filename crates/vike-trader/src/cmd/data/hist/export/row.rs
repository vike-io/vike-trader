//! One stored row, rendered: the column roster per kind, the `--levels` fold, and the `jsonl` and `csv` lines.

use serde_json::{Value, json};
use vike_marketdata::{
    Bar, L2Book, L2BookUpdate, L2BookUpdateKind, PerpMetric, TickQuote, TickTrade, apply_book_event,
};
use vike_model::time::epoch_ms_to_utc_timestamp;

use super::Spec;

/// One rendered column: its NAME, and its value for this row — `None` when this row does not carry
/// it.
///
/// ⚠ **One roster per kind serves BOTH file formats**: `jsonl` reads the name as a key and `csv` reads it as a
/// header, so a field
/// cannot arrive in one form and be missing from the other. It is also what lets [`super::Kind::columns`]
/// answer for an EMPTY export, where there is no row to derive a header from.
type Column<T> = (&'static str, fn(&Spec, &T) -> Option<Value>);

/// ONE row, rendered: every column of its kind's roster, in roster order, each carrying its value
/// or the absence of one.
///
/// ⚠ **An ABSENT column is kept rather than filtered**, which is what makes one type serve both
/// formats: `csv` needs the COLUMN even when the value is missing (dropping it would shift every
/// field to its right by one for that row — the failure a CSV reader cannot detect), while `jsonl`
/// needs the ABSENCE (a key spelled `null` reads as "the venue said null"). An alias rather than
/// the type written out at each of six signatures, so `clippy::type_complexity` has nothing to say
/// and a reader has one place to learn what a cell means.
pub(super) type Cells = Vec<(&'static str, Option<Value>)>;

/// A bar's columns: `super::super::get::json_row`'s, in its order and with its keys — pinned equal by
/// `the_bar_row_is_the_same_shape_get_emits`, so `get --format jsonl` and `export --format jsonl` cannot
/// describe one bar differently.
pub(super) const BAR_COLUMNS: [Column<Bar>; 10] = [
    ("venue", |s: &Spec, _: &Bar| Some(json!(s.venue))),
    ("symbol", |s: &Spec, _: &Bar| Some(json!(s.symbol))),
    // Present by construction: `parse_spec` gives a bar spec an interval. `unwrap_or_default` over
    // an `expect` because a renderer is the wrong place to panic on a malformed row.
    ("interval", |s: &Spec, _: &Bar| Some(json!(s.interval.clone().unwrap_or_default()))),
    ("timestamp", |_: &Spec, b: &Bar| Some(json!(b.timestamp))),
    ("timestamp_utc", |_: &Spec, b: &Bar| Some(json!(epoch_ms_to_utc_timestamp(b.timestamp)))),
    ("open", |_: &Spec, b: &Bar| Some(json!(b.open))),
    ("high", |_: &Spec, b: &Bar| Some(json!(b.high))),
    ("low", |_: &Spec, b: &Bar| Some(json!(b.low))),
    ("close", |_: &Spec, b: &Bar| Some(json!(b.close))),
    ("volume", |_: &Spec, b: &Bar| Some(json!(b.volume))),
];

/// A quote's columns.
///
/// ⚠ `local_timestamp` IS carried, and it is the one column here a reader might think is noise. It is the
/// MACHINE RECEIVE instant of a dual-timestamp capture, and `vike_marketdata::TickQuote`'s own doc
/// says feed latency is *"later REPLAYED, not modeled; uncapturable retroactively"* — so an export
/// that dropped it would hand somebody a tape they cannot ever reconstruct it for. `0` means not
/// stamped, which is that field's own convention and is carried through rather than blanked.
///
/// ⚠ The tick's OWN `symbol` field is NOT a column: it is *"empty for single-symbol paths"* and
/// this read is exactly one of those, so it would be an always-empty column beside the `symbol`
/// the spec already names — a field meaning "not applicable here" wearing the spelling of a value.
/// That is `super::super::get::json_row`'s argument for not serializing `Bar` wholesale, applied to the
/// two tick shapes.
pub(super) const QUOTE_COLUMNS: [Column<TickQuote>; 9] = [
    ("venue", |s: &Spec, _: &TickQuote| Some(json!(s.venue))),
    ("symbol", |s: &Spec, _: &TickQuote| Some(json!(s.symbol))),
    ("timestamp", |_: &Spec, q: &TickQuote| Some(json!(q.timestamp))),
    ("timestamp_utc", |_: &Spec, q: &TickQuote| {
        Some(json!(epoch_ms_to_utc_timestamp(q.timestamp)))
    }),
    ("local_timestamp", |_: &Spec, q: &TickQuote| Some(json!(q.local_timestamp))),
    ("bid", |_: &Spec, q: &TickQuote| Some(json!(q.bid))),
    ("ask", |_: &Spec, q: &TickQuote| Some(json!(q.ask))),
    ("bid_size", |_: &Spec, q: &TickQuote| Some(json!(q.bid_size))),
    ("ask_size", |_: &Spec, q: &TickQuote| Some(json!(q.ask_size))),
];

/// A trade's columns. `local_timestamp` and the omitted `symbol` field are [`QUOTE_COLUMNS`]'s argument
/// unchanged.
///
/// ⚠ `is_buyer_maker` is the AGGRESSOR side and is a `bool` rather than a word: `true` means the
/// buyer was the resting maker, i.e. the SELLER lifted. It is rendered as JSON `true`/`false` in
/// both forms rather than as `buy`/`sell`, because naming the side is a convention this workspace
/// settles per venue and a file is the wrong place to bake one in.
pub(super) const TRADE_COLUMNS: [Column<TickTrade>; 8] = [
    ("venue", |s: &Spec, _: &TickTrade| Some(json!(s.venue))),
    ("symbol", |s: &Spec, _: &TickTrade| Some(json!(s.symbol))),
    ("timestamp", |_: &Spec, t: &TickTrade| Some(json!(t.timestamp))),
    ("timestamp_utc", |_: &Spec, t: &TickTrade| {
        Some(json!(epoch_ms_to_utc_timestamp(t.timestamp)))
    }),
    ("local_timestamp", |_: &Spec, t: &TickTrade| Some(json!(t.local_timestamp))),
    ("price", |_: &Spec, t: &TickTrade| Some(json!(t.price))),
    ("size", |_: &Spec, t: &TickTrade| Some(json!(t.size))),
    ("is_buyer_maker", |_: &Spec, t: &TickTrade| Some(json!(t.is_buyer_maker))),
];

/// A recorded book event's columns, for both book lanes (`book` and `depth` store one row type).
///
/// ⚠ **One row per recorded EVENT, exactly as recorded, never a folded book**: a snapshot, a delta
/// (a level with quantity `0` removes it) or a stream-health marker with no levels. That is what
/// makes the file POINT IN TIME: a reader replays it through `vike_marketdata::apply_book_event`, the
/// recorded chain's one rule, and holds at every instant the book the recorder held, gaps included.
/// `sequence` is the feed-local chain number that rule checks, and `local_timestamp` is the receive
/// instant ([`QUOTE_COLUMNS`]'s argument). `--levels N` writes the same columns for the folded top
/// N instead ([`BookTopLevels`]), with the same replay property for that top.
///
/// ⚠ `event` is `L2BookUpdateKind`'s own serde spelling (`Snapshot`, `Delta`, `GapStart`, `Stale`,
/// `LiveResume`), the one the command journal already writes, so no second vocabulary is coined
/// here; the column is not called `kind` because `--kind` already names the store kind.
///
/// ⚠ `bids`/`asks` are JSON arrays of `[price, quantity]` pairs, the level's own wire shape
/// (`vike_marketdata::L2BookLevel` serialises as a two-element array). A level count varies by event,
/// so a flat column per level cannot hold them; in `csv` the array is one QUOTED field
/// ([`csv_field`]'s rule, for its commas), and `jsonl` is the form to prefer for a book.
pub(super) const BOOK_COLUMNS: [Column<L2BookUpdate>; 10] = [
    ("venue", |s: &Spec, _: &L2BookUpdate| Some(json!(s.venue))),
    ("symbol", |s: &Spec, _: &L2BookUpdate| Some(json!(s.symbol))),
    ("timestamp", |_: &Spec, u: &L2BookUpdate| Some(json!(u.timestamp))),
    ("timestamp_utc", |_: &Spec, u: &L2BookUpdate| {
        Some(json!(epoch_ms_to_utc_timestamp(u.timestamp)))
    }),
    ("local_timestamp", |_: &Spec, u: &L2BookUpdate| Some(json!(u.local_timestamp))),
    ("sequence", |_: &Spec, u: &L2BookUpdate| Some(json!(u.sequence))),
    ("event", |_: &Spec, u: &L2BookUpdate| Some(json!(u.kind))),
    ("tick_size", |_: &Spec, u: &L2BookUpdate| Some(json!(u.tick_size))),
    ("bids", |_: &Spec, u: &L2BookUpdate| Some(json!(u.bids))),
    ("asks", |_: &Spec, u: &L2BookUpdate| Some(json!(u.asks))),
];

/// A funding settlement's columns, what a `VENUE:SYMBOL:funding` spec reads ([`super::is_funding`]): since decision
/// 0328 the rate is no bar but a `kind=perp_metrics` row, each metric absent where no producer set it.
pub(super) const FUNDING_COLUMNS: [Column<PerpMetric>; 9] = [
    ("venue", |s: &Spec, _: &PerpMetric| Some(json!(s.venue))),
    ("symbol", |s: &Spec, _: &PerpMetric| Some(json!(s.symbol))),
    ("interval", |s: &Spec, _: &PerpMetric| Some(json!(s.interval.clone().unwrap_or_default()))),
    ("timestamp", |_: &Spec, r: &PerpMetric| Some(json!(r.ts))),
    ("timestamp_utc", |_: &Spec, r: &PerpMetric| Some(json!(epoch_ms_to_utc_timestamp(r.ts)))),
    ("funding_rate", |_: &Spec, r: &PerpMetric| r.funding_rate.map(|v| json!(v))),
    ("mark", |_: &Spec, r: &PerpMetric| r.mark.map(|v| json!(v))),
    ("premium", |_: &Spec, r: &PerpMetric| r.premium.map(|v| json!(v))),
    ("open_interest", |_: &Spec, r: &PerpMetric| r.open_interest.map(|v| json!(v))),
];

/// Render one row's cells against its kind's roster — the ONE fold every kind shares, so the
/// roster is the only thing that differs between them.
fn cells<T>(roster: &[Column<T>], spec: &Spec, row: &T) -> Cells {
    roster.iter().map(|(name, get)| (*name, get(spec, row))).collect()
}

/// One bar's cells.
pub(super) fn bar_cells(spec: &Spec, bar: &Bar) -> Cells {
    cells(&BAR_COLUMNS, spec, bar)
}

/// One quote's cells.
pub(super) fn quote_cells(spec: &Spec, q: &TickQuote) -> Cells {
    cells(&QUOTE_COLUMNS, spec, q)
}

/// One trade's cells.
pub(super) fn trade_cells(spec: &Spec, t: &TickTrade) -> Cells {
    cells(&TRADE_COLUMNS, spec, t)
}

/// One recorded book event's cells (either book lane).
pub(super) fn book_cells(spec: &Spec, u: &L2BookUpdate) -> Cells {
    cells(&BOOK_COLUMNS, spec, u)
}

/// One funding settlement's cells.
pub(in crate::cmd::data::hist) fn funding_cells(spec: &Spec, r: &PerpMetric) -> Cells {
    cells(&FUNDING_COLUMNS, spec, r)
}

/// `--levels N`: a recorded book chain, folded, written as the best `levels` a side, EXACTLY.
///
/// Every event folds through `vike_marketdata::apply_book_event` on its own grid, the recorded
/// chain's one rule (the simulator's replay folds it the same way). An event it APPLIES (a snapshot,
/// an in-sequence delta) is written as a `Snapshot` carrying the event's own time and sequence, the
/// book's grid and the top `levels` of the book after it ([`L2Book::top_n`]). An event it does not
/// apply (a stream-health marker, a delta across a hole, an orphan delta) is written as recorded: the
/// chain refuses it on replay too, so a reader that replays the file holds no book exactly where the
/// recorder held none. So replaying the file gives the top `levels` of the recorded book at every
/// instant (`export_tests`' `replaying_the_top_levels_gives_the_top_of_the_recorded_book`), with
/// the one limit the plain export has too: a book anchored before `--from` is unknown until the
/// range's first snapshot.
///
/// ⚠ It holds ONE book across the whole walk, so the windows of the walk fold as one chain.
pub(super) struct BookTopLevels {
    levels: usize,
    slot: Option<L2Book>,
}

impl BookTopLevels {
    pub(super) fn new(levels: usize) -> Self {
        Self { levels, slot: None }
    }

    /// The row written for the next recorded event, in feed order.
    pub(super) fn row(&mut self, event: &L2BookUpdate) -> L2BookUpdate {
        let applied = apply_book_event(&mut self.slot, event, event.tick_size, |book| book);
        match (applied, &self.slot) {
            (true, Some(book)) => {
                let (bids, asks) = book.top_n(self.levels);
                L2BookUpdate {
                    timestamp: event.timestamp,
                    local_timestamp: event.local_timestamp,
                    sequence: event.sequence,
                    kind: L2BookUpdateKind::Snapshot,
                    tick_size: book.tick_size,
                    bids,
                    asks,
                    symbol: event.symbol,
                }
            }
            _ => event.clone(),
        }
    }
}

/// One row as a JSON object — the `jsonl` line.
///
/// ⚠ **An ABSENT cell is OMITTED, never written as `null`**, which is `super::super::get::json_row`'s rule
/// and the reason the two are pinned equal: an `Option` field is `None` in the model *because the
/// producer did not know*, and a key spelled `null` reads as "the venue said null". A key that is
/// not there says nobody said.
pub(super) fn jsonl_line(cells: &Cells) -> String {
    cells_json(cells).to_string()
}

/// One row as a JSON object, [`jsonl_line`]'s value: an absent cell omitted.
pub(in crate::cmd::data::hist) fn cells_json(cells: &Cells) -> Value {
    let mut row = serde_json::Map::new();
    for (name, value) in cells {
        if let Some(v) = value {
            row.insert((*name).to_string(), v.clone());
        }
    }
    Value::Object(row)
}

/// One row as a CSV line — and the NULL SPELLING, which is one of the three decisions this format
/// needed.
///
/// ⚠ **An absent cell is an EMPTY FIELD, not the word `null`.** CSV has no null literal, and every
/// reader that matters (pandas, DuckDB, a spreadsheet) treats an empty field as missing while
/// `null` parses as TEXT and poisons the column's type for every row. The cost is stated rather
/// than hidden: **CSV cannot distinguish an absent value from a non-finite one**, because
/// `serde_json` renders a NaN or an infinity as `null` (its `Number::from_f64` refuses them) and
/// both land here as an empty field. `jsonl` is the form that keeps them apart — an absent KEY
/// versus a key whose value is `null` — and that is a reason to prefer it, said here rather than
/// discovered.
pub(super) fn csv_line(cells: &Cells) -> String {
    cells
        .iter()
        .map(|(_, value)| match value {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) => csv_field(s),
            Some(v) => csv_field(&v.to_string()),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The CSV HEADER — the second of the three decisions: **always present, exactly once, at the top
/// of the file**, whether or not any row follows.
///
/// A headerless CSV is a file whose columns are a fact about the version of this binary that wrote
/// it, and an EMPTY export with no header is a zero-byte file indistinguishable from a failed one.
pub(super) fn csv_header(columns: &[&str]) -> String {
    columns.iter().map(|n| csv_field(n)).collect::<Vec<_>>().join(",")
}

/// The QUOTING RULE — the third decision: **RFC 4180 minimal**. A field is quoted if and only if it
/// contains a comma, a double quote, a CR or an LF; inside quotes a `"` is doubled.
///
/// ⚠ **Minimal rather than quote-everything**, so a numeric column stays numeric to a reader that
/// infers types from the absence of quotes — which is most of them. In practice almost nothing here
/// quotes: the values are numbers, timestamps and venue/symbol identifiers. The rule exists for the
/// ones that can — a Polymarket group label, a symbol carrying punctuation — where a bare comma
/// would silently shift every column to its right for one row, the failure mode a CSV reader cannot
/// detect.
pub(super) fn csv_field(raw: &str) -> String {
    if raw.contains([',', '"', '\r', '\n']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_string()
    }
}
