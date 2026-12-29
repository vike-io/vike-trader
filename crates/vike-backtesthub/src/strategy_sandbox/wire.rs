//! The frames on a sandboxed backtest's protocol channel: the CHILD PIPE's codec (`vike_hub_protocol::child_pipe`,
//! which the live verb's pipe speaks too, so the one child binary speaks one framing): the node wire's
//! big-endian `u32` length, then a body of at most `vike_hub_protocol::frame::MAX_FRAME_LEN`. Every body is
//! MSGPACK but a BAR part's, which is the datahub's own binary bar-columns body
//! (`vike_datahub_client::proto::BAR_COLUMNS`, the layout `HistoryStoreDatahub` reads the bars in: decision
//! 0281's amendment of 2026-11-18, the owner's ruling that bulk numbers do not cross as re-encoded msgpack), and a
//! TICK part's (quotes, trades, book updates, depth), which is the same codec's columns body of that read
//! (under the read's own magic, [`TICK_COLUMNS`]). A part is SPLICED from bodies already encoded
//! ([`columns_part_into`]: the daemon's cache keeps its days so, and any other answer is encoded once).
//! Msgpack, not JSON, because JSON writes a NaN as `null` and cannot read it back: a stored row's non-finite price
//! must reach the run as the in-process read gave it (a bar column keeps every bit of a price; an OPTIONAL that is
//! not finite crosses absent, the bar-columns rule, which is how the datahub hands it to this process in the first
//! place).
//!
//! **The bodies are POSITIONAL** (`child_pipe::write_message`: a struct is an array of its fields), behind the one
//! same-build handshake: each side's FIRST frame is its build (`vike_buildinfo::summary`, which the binary hands in:
//! `strategy_sandbox::use_build` on the hub's side, `serve_child`'s `identity` on the child's), and each refuses another
//! build in words before it reads a message (`child_pipe::check_build`; the hub and its child are one executable,
//! so they differ only when a deploy replaced it under a running hub). ⚠ **The frames whose payload type leaves a
//! field out before its last one cross NAMED** (`child_pipe::write_message_named`), because positional would read
//! every later field into the wrong slot: [`ChildRequest`] (`Request`'s point override), the single-value answers
//! (`SymbolProperties::tick_scheme`, `Instrument`'s optional tail),
//! [`ChildFrame::ParamscanRow`] (a summarized search's row, a point's summary), [`ChildFrame::StudioRun`],
//! [`ChildFrame::Answer`] and [`ChildFrame::Report`] (a `Response` reaches every report type) and
//! [`ChildFrame::Summary`] (a summary's document leaves its ids out when it has none). They are one frame each a run
//! or a point; the bulk (a run's trades, its curve, a report's closed rows) is positional or a `bin` inside them.
//! `strategy_sandbox_tests.rs`'s `every_frame_crosses_positional_as_it_crosses_named` holds both lists.
//!
//! ⚠ **The bulk crosses in binary columns, and through SHARED MEMORY where the box offers it** (decision 0281's
//! amendment of 2026-12-10 on shared memory, `super::bulk`'s module doc). A run's trades cross as ONE `bin` of typed
//! columns ([`trade_columns`]: the client wire's `table` form costs three msgpack passes a side), a `RunResult` answer
//! as [`ChildFrame::Run`] (the record with its trades in those columns beside it), a single backtest's report as
//! [`ChildFrame::Report`] and a saved run's as [`ChildFrame::StudioRun`] (the report with its closed rows and trade
//! ledger in columns beside it, [`report_bulk`]; a saved run's ledger stays in the child), an event log's bytes as
//! one `bin` ([`log_events`]: their serde default is one msgpack integer a byte). Where the child was handed a region,
//! each part of a bar or tick answer is written into it ([`ReadAnswerFrame::InRegion`] in the part's place), and the
//! child's LAST frames (a summarized run's held parts, the saved run, the answer) are written into it one after
//! another, the pipe carrying one [`ChildFrame::InRegion`] after them; what does not fit crosses the pipe in the frames
//! above.
//!
//! In order: each side writes its build, then the parent writes ONE [`ChildRequest`] frame, the request as it
//! arrived. The child then writes [`ChildFrame`]s: each [`ChildFrame::Read`] is answered by the parent with
//! [`ReadAnswerFrame::Rows`] parts and ONE [`ReadAnswerFrame::Done`] (or one [`ReadAnswerFrame::Failed`]): rows in
//! parts of at most [`ROWS_PER_FRAME`], BARS as ONE [`ReadAnswerFrame::Count`] (how many bars follow, so the child
//! sizes its rows once) then bar-columns parts of at most [`BARS_PER_FRAME`], TICKS the same way in tick-columns
//! parts of at most [`TICKS_PER_FRAME`] (a part in place of a `Rows`, told apart by its magic, [`is_columns_part`]),
//! a single value as one part. The child may have SEVERAL reads in flight (it writes them back to back, the parent
//! fetches up to `super::relay`'s `READ_WORKERS` of them at once), and the parent writes the answers in REQUEST
//! order, each whole before the next (one it cannot write whole is ended by a `Failed`), so the
//! frames stay in order: no answer carries a tag (decision 0281's amendment of 2026-11-19, "Several reads in
//! flight"). The last child frame is ONE
//! [`ChildFrame::Answer`]: the `Response` the in-process daemon would have written (a `RunResult` as
//! [`ChildFrame::Run`], a single backtest's report as [`ChildFrame::Report`], a summarized single run's summary as its
//! document, [`ChildFrame::Summary`], which the parent saves and answers as the wire's). A SUMMARIZED single run's
//! child writes, before it, its
//! [`ChildFrame::HeldTrades`] parts, then its [`ChildFrame::HeldCurve`] parts or, when the
//! store pins its bars, ONE [`ChildFrame::HeldLog`] in their place, which the parent holds, and ONE
//! [`ChildFrame::StudioRun`], which the parent saves; a summarized PROFILE search writes one
//! [`ChildFrame::ParamscanRow`] a row and then ONE [`ChildFrame::ParamscanTail`]. Only
//! the READ verbs below exist on this wire, so a child can neither write nor delete. These answer frames are the
//! backtest data relay's own; the live verb's frames are F5's.

pub(crate) mod report_bulk;

use std::io::{self, Write};

use serde::{Deserialize, Serialize};
use vike_backtesthub_client::proto::Response;
use vike_backtesthub_client::report::ReportWire;
use vike_backtesthub_client::wire_studio::TradingRecordWire;
use vike_data::{HistoryStoreError, PlannedRead, SeriesId, TimestampRange};
use vike_datahub_client::proto::{
    BAR_COLUMNS_MAGIC, BOOK_UPDATE_COLUMNS, ColumnRow, ColumnsMagic, DEPTH_COLUMNS, QUOTE_COLUMNS,
    TRADE_COLUMNS, decode_bar_columns_into, decode_columns_into, splice_columns_within,
};
use vike_hub_protocol::frame::MAX_FRAME_LEN;
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, StoreKindId, Trade};

/// The frame `vike_hub_protocol::child_pipe::write_message_named` writes for `ReadAnswerFrame::Rows(&kept)` when both halves of the [`KeptAnswer`] are
/// `Ok(Some(..))`, built from the halves' msgpack arrays as the store holds them (`vike_data::EncodedKept`, the datahub
/// handle's stamped cache): the enum wrappers `rmp_serde` writes around them (`{"Rows": [{"Ok": rows}, {"Ok":
/// splits}]}`: a newtype variant is a one-entry map, `Some` is its value), then the arrays copied in. No row is decoded
/// or encoded; the bytes are that writer's (a kept answer crosses NAMED: this module's doc), which `strategy_sandbox_tests.rs` holds equal.
pub(crate) fn write_kept_frame<W: Write>(
    w: &mut W,
    kept: &vike_data::EncodedKept,
) -> io::Result<()> {
    const ROWS: &[u8] = &[0x81, 0xa4, b'R', b'o', b'w', b's', 0x92];
    const OK: &[u8] = &[0x81, 0xa2, b'O', b'k'];
    let (rows, splits) = (kept.rows.as_slice(), kept.splits.as_slice());
    let mut frame = Vec::with_capacity(4 + ROWS.len() + 2 * OK.len() + rows.len() + splits.len());
    frame.extend_from_slice(&[0; 4]);
    for part in [ROWS, OK, rows, OK, splits] {
        frame.extend_from_slice(part);
    }
    seal(&mut frame)?;
    w.write_all(&frame)?;
    w.flush()
}

/// The length prefix written over the four bytes `frame` opens with, or the body refused over the cap.
fn seal(frame: &mut [u8]) -> io::Result<()> {
    let len = u32::try_from(frame.len() - 4)
        .ok()
        .filter(|l| *l <= MAX_FRAME_LEN)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame over the cap"))?;
    frame[..4].copy_from_slice(&len.to_be_bytes());
    Ok(())
}

/// Rows per [`ReadAnswerFrame::Rows`] part, `vike_datahub_client::HistoryStoreDatahub`'s page size: a ROW
/// count cannot bound bytes, so the parent halves a part that would exceed the frame cap.
pub(crate) const ROWS_PER_FRAME: usize = 10_000;

/// Bars per bar-columns part ([`columns_part_into`]): about 1.2 MB of columns, small enough that the parent's one
/// reused frame stays in cache, and far under the frame cap, so no part is ever halved.
pub(crate) const BARS_PER_FRAME: usize = 16_384;

/// Ticks per tick-columns part ([`columns_part_into`]): a quote row is 49 bytes of columns and a trade 33, so a part
/// is under 1 MB, as a bar part is. A book row carries its levels, so a part of deep books may pass the frame cap: the
/// parent halves it before a byte of it is written.
pub(crate) const TICKS_PER_FRAME: usize = 16_384;

/// The rows of `runs` (each the rows `cut` of one plain `magic` body of `R`: an answer's kept or encoded bodies), read
/// as one, as ONE frame of the relay in `frame` (emptied first, so one buffer serves every part): the length prefix,
/// then the datahub's own `magic` columns body SPLICED from the runs
/// (`vike_datahub_client::proto::splice_columns_within`: each column's stretch copied, no row decoded or encoded, byte
/// for byte the body their rows encode to), no compression (a pipe on one box is no thin link). A part over the
/// frame cap is refused ([`io::ErrorKind::InvalidData`]) from its counted length, before a byte of it is built, so the
/// caller halves it and `frame` never grows past the cap; a run that is not such a body fails with any other kind.
pub(crate) fn columns_part_into<R: ColumnRow>(
    frame: &mut Vec<u8>,
    magic: &ColumnsMagic,
    runs: &[(&[u8], std::ops::Range<usize>)],
) -> io::Result<()> {
    frame.clear();
    frame.extend_from_slice(&[0; 4]);
    let room = MAX_FRAME_LEN as usize;
    if !splice_columns_within::<R>(frame, magic, runs, room).map_err(io::Error::other)? {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame over the cap"));
    }
    seal(frame)
}

/// The frame of a bar part ENCODED from `rows`: the bytes the relay wrote before it spliced kept bodies, which the
/// tests hold [`columns_part_into`] to.
#[cfg(test)]
pub(crate) fn bar_part_into(frame: &mut Vec<u8>, rows: &[Bar]) -> io::Result<()> {
    tick_part_into(frame, &vike_datahub_client::proto::BAR_COLUMNS, rows)
}

/// The tick reads this pipe answers in columns, each by its own reply's magic (`vike_datahub_client::proto`'s table):
/// `ScanQuotes`, `ScanTrades`, `ScanBookUpdates`, `ScanDepth`. `ScanPerpMetrics` is not one: its optional
/// `open_interest` would cross absent where it is not finite (the codec's rule), and msgpack keeps it.
pub(crate) const TICK_COLUMNS: [ColumnsMagic; 4] =
    [QUOTE_COLUMNS, TRADE_COLUMNS, BOOK_UPDATE_COLUMNS, DEPTH_COLUMNS];

/// `rows` as ONE frame of the tick relay in `frame` (emptied first), ENCODED from them
/// (`vike_datahub_client::proto::encode_columns_into`): the bytes the relay wrote before it spliced kept bodies, which
/// the tests hold [`columns_part_into`] to. A part over the frame cap is refused ([`io::ErrorKind::InvalidData`])
/// before it is encoded.
#[cfg(test)]
pub(crate) fn tick_part_into<R: ColumnRow>(
    frame: &mut Vec<u8>,
    magic: &ColumnsMagic,
    rows: &[R],
) -> io::Result<()> {
    if vike_datahub_client::proto::columns_len(rows) > MAX_FRAME_LEN as usize {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame over the cap"));
    }
    frame.clear();
    frame.extend_from_slice(&[0; 4]);
    vike_datahub_client::proto::encode_columns_into(frame, magic, rows);
    seal(frame)
}

/// Whether `body` is a columns part (a bar part, `BAR_COLUMNS_MAGIC`, or a tick part, [`TICK_COLUMNS`]) rather than
/// a msgpack frame: every magic opens with a NUL, the integer 0, which no [`ReadAnswerFrame`] is.
pub(crate) fn is_columns_part(body: &[u8]) -> bool {
    body.starts_with(&BAR_COLUMNS_MAGIC) || TICK_COLUMNS.iter().any(|m| body.starts_with(&m.plain))
}

/// One bar part's frame `body` back as its rows, appended straight to `out`
/// (`vike_datahub_client::proto::decode_bar_columns_into`: no part is built apart and copied after). REFUSED,
/// never read short, unless it is exactly one bar-columns body (the codec checks every length, the presence
/// bits, the symbol runs against the rows and each symbol's UTF-8 before it appends a bar): a msgpack part (a
/// parent of an older build) or a cut or garbled body fails, saying what is wrong, and appends nothing.
pub(crate) fn push_bar_part(body: &[u8], out: &mut Vec<Bar>) -> Result<(), HistoryStoreError> {
    let refused = |why: &str| {
        HistoryStoreError::Io(format!(
            "the strategy sandbox read a bar part it cannot decode: {why}"
        ))
    };
    if !body.starts_with(&BAR_COLUMNS_MAGIC) {
        return Err(refused("it is not a bar-columns body"));
    }
    decode_bar_columns_into(body, out).map(|_| ()).map_err(|e| refused(&e))
}

/// One tick part's frame `body` back as its rows, appended straight to `out`, [`push_bar_part`]'s rule for a
/// `magic` read (`vike_datahub_client::proto::decode_columns_into`): REFUSED, never read short, unless it is exactly
/// one plain `magic` columns body; a body of another magic, a msgpack part, or a cut or garbled one fails, saying
/// what is wrong, and appends nothing.
pub(crate) fn push_tick_part<R: ColumnRow>(
    body: &[u8],
    magic: &ColumnsMagic,
    out: &mut Vec<R>,
) -> Result<(), HistoryStoreError> {
    let refused = |why: &str| {
        HistoryStoreError::Io(format!(
            "the strategy sandbox read a {} part it cannot decode: {why}",
            magic.name
        ))
    };
    if !body.starts_with(&magic.plain) {
        return Err(refused(&format!("it is not a {}-columns body", magic.name)));
    }
    decode_columns_into(body, magic, out).map(|_| ()).map_err(|e| refused(&e))
}

/// The row count a [`ReadAnswerFrame::Count`] `body` states; `None` for any other body (a columns part, a `Rows`).
pub(crate) fn row_count(body: &[u8]) -> Option<usize> {
    if is_columns_part(body) {
        return None;
    }
    match rmp_serde::from_slice::<ReadAnswerFrame<serde::de::IgnoredAny>>(body) {
        Ok(ReadAnswerFrame::Count(count)) => Some(count),
        _ => None,
    }
}

/// The PARENT's first frame: the request as it arrived, the sweep cap this daemon runs under
/// (`vike_backtest::search::paramscan::threads::paramscan_threads`: the `preferences.sweep_threads` row the daemon
/// installed, which the child cannot read), so a sweep in the child spends what it would here, and per MOUNT in
/// mount order (one for a `[strategy]` run, a portfolio's each: `super::resolve`), the strategy file's TEXT as the hub
/// read it (the child reads no folder) and the model TEXTS the hub read for the file's `type = "model"` keys, by run
/// id (`super::model_texts_of`; empty for a file with none). A `.rs` run's child loaded one artifact per mount, in the
/// same order, and refuses a frame whose mount count is not its artifact count; a script's child, named none, compiles
/// each mount's `.rhai` text. Last, the user indicators this process installed, as `(name, source)`
/// (`vike_rhai::installed_user_sources`), which a script's child compiles and installs. The datahub's KEPT instrument
/// rows are not in it: the child asks for the venues it reads ([`StoreRead::KeptInstruments`]). `R`/`T`/`M` are
/// `&Request`/`&str`/`&BTreeMap` when written and `Request`/`String`/`BTreeMap` when read.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ChildRequest<R, T, M> {
    pub(crate) request: R,
    pub(crate) paramscan_threads: usize,
    pub(crate) mounts: Vec<(T, M)>,
    pub(crate) indicators: Vec<(String, String)>,
}

/// A frame the CHILD writes.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum ChildFrame {
    /// One history read the run makes, answered by [`ReadAnswerFrame`]s.
    Read(StoreRead),
    /// A part of a SUMMARIZED single run's trades (`crate::run_summary`), at most [`ROWS_PER_FRAME`] of them. The
    /// parent holds them for paging. In typed columns ([`trade_columns`]).
    HeldTrades(#[serde(with = "trade_columns")] Vec<Trade>),
    /// A part of a summarized SINGLE run's whole equity curve, at most [`ROWS_PER_FRAME`] steps of it, in step
    /// order (decision 0078's amendment of 2026-11-18): the parent joins them and holds the curve for
    /// `Request::ReadCurve`.
    HeldCurve(vike_backtesthub_client::summary::CurvePageWire),
    /// A summarized SINGLE bar run's event log IN PLACE of its [`ChildFrame::HeldCurve`] parts (decision 0078's
    /// amendment of 2026-11-19 on what the hub holds), sent only when the parent's store pinned every bar the run
    /// marked ([`StoreRead::BarDays`], `super::pinned_log`): the parent holds it, rebuilds the curve from it on
    /// demand, and saves it.
    HeldLog(Box<crate::run_summary::HeldLog>),
    /// The saved run a Studio single run of the file left, ahead of its answer: the parent saves it, no client
    /// reads it. Its report's closed rows cross beside it in columns ([`report_bulk::ReportBulk`]); its trade ledger
    /// stays in the child, and the parent makes it from the run's held trades (`super::hold_from_child`).
    StudioRun(Box<crate::backtesthub_server::saved_run::StudioRun>, report_bulk::ReportBulk),
    /// One row of a summarized PROFILE search, best first (decision 0078's amendment of 2026-11-19): its summary,
    /// which the parent holds, and its whole JSON, which the parent writes into the saved run; `None` when the row
    /// with its JSON would pass the frame cap (past the saved search's row cap too: the parent stops the search,
    /// `crate::backtesthub_server::saved_run::MAX_SAVED_ROW_BYTES`).
    ParamscanRow(
        Box<vike_backtesthub_client::document::ParamscanRowSummaryDocument>,
        Option<String>,
    ),
    /// The summarized search's whole report with no rows, as JSON, after its last row: what closes the saved run's
    /// `report.json`.
    ParamscanTail(String),
    /// The finished answer, the last frame the child writes.
    Answer(Box<Response>),
    /// A `Response::RunResult` answer in [`ChildFrame::Answer`]'s place: the record with no trade, and its trades in
    /// typed columns ([`trade_columns`]). NAMED, as the answer is.
    Run(Box<TradingRecordWire>, #[serde(with = "trade_columns")] Vec<Trade>),
    /// A summarized SINGLE run's summary in [`ChildFrame::Answer`]'s place, as its DOCUMENT (backtesthub protocol
    /// 10): the parent holds and saves the document, its words and ids, and answers the client its wire form
    /// (`crate::run_summary::hold_summary`), which carries no words to save. NAMED, as the answer is.
    Summary(Box<vike_backtesthub_client::document::RunSummaryDocument>),
    /// The shared region's first `len` bytes hold the child's last frames so far, framed as on this pipe
    /// (`super::bulk`), read in this frame's place: the answer among them, or, when the region had no room left, the
    /// rest on the pipe after this frame.
    InRegion(u64),
    /// A single backtest's `Response::Report` in [`ChildFrame::Answer`]'s place: the report with no closed row and no
    /// trade ledger, and those beside it in columns ([`report_bulk::ReportBulk`]), which the parent puts back. NAMED,
    /// as the answer is.
    Report(Box<ReportWire>, report_bulk::ReportBulk),
}

/// [`ChildFrame::HeldTrades`] written from BORROWED trades, its very bytes (msgpack names an enum's variant, never its
/// type), so a part goes up with no trade cloned (a 16-symbol portfolio of a million bars each holds 400,000).
#[derive(Serialize)]
pub(crate) enum HeldTradesOut<'a> {
    HeldTrades(#[serde(serialize_with = "trade_columns::serialize")] &'a [Trade]),
}

/// The history reads a backtest makes (`vike_data::HistoryStore`'s read verbs on the run path), each with
/// its arguments. Every other store verb is refused inside the child and never crosses.
///
/// `Eq` and `Hash` are the child's read cache's key (`super::pipe_store`'s `Shared`): two reads are one exactly when
/// their frames are one text (`store_read_key_tests`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum StoreRead {
    LoadBars {
        venue: SeriesOrigin,
        symbol: String,
        interval: BarInterval,
        range: TimestampRange,
    },
    LoadBarsSourcedCapped {
        venue: SeriesOrigin,
        source: String,
        symbol: String,
        interval: BarInterval,
        range: TimestampRange,
        budget: Option<usize>,
    },
    ScanQuotes {
        venue: SeriesOrigin,
        symbol: String,
        range: TimestampRange,
    },
    ScanTrades {
        venue: SeriesOrigin,
        symbol: String,
        range: TimestampRange,
    },
    ScanBookUpdates {
        venue: SeriesOrigin,
        symbol: String,
        range: TimestampRange,
    },
    ScanDepth {
        venue: SeriesOrigin,
        symbol: String,
        range: TimestampRange,
    },
    ScanCohort {
        venue: SeriesOrigin,
        asset: String,
        range: TimestampRange,
    },
    ScanPerpMetrics {
        venue: SeriesOrigin,
        symbol: String,
        range: TimestampRange,
    },
    PropertiesAsOf {
        venue: SeriesOrigin,
        symbol: String,
        timestamp: i64,
    },
    /// The ordinal a trade-count bar run numbers its first trade by (`HistoryStore::trade_ordinal`, decision 0315),
    /// answered as ONE value.
    TradeOrdinal {
        venue: SeriesOrigin,
        symbol: String,
        at: i64,
    },
    ListSeries,
    Inventory,
    SeriesGaps(SeriesId),
    SeriesFacts(SeriesId),
    /// The option-chain rows a profile's `[data.options]` legs are priced from.
    ScanChain {
        venue: SeriesOrigin,
        underlying: String,
        range: TimestampRange,
    },
    /// The kept instrument rows and share splits of `venues` (`None`: every venue's), answered as ONE value
    /// ([`KeptAnswer`]): `HistoryStore::kept_instruments_and_splits_of`, asked once the run knows the venues it reads;
    /// each venue of `names` only the rows its names are looked up in (`HistoryStore::kept_instruments_and_splits_of_names`).
    /// `names` LAST and left out when empty, so a read without names is the frame it was.
    KeptInstruments {
        venues: Option<Vec<SeriesOrigin>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        names: Vec<vike_data::KeptNames>,
    },
    /// The store's day stamps of a series' bars over `range` (`HistoryStore::series_days` of a bar read, the datahub's `SeriesDays`),
    /// answered as ONE value: the pin check a summarized single run's child makes before it sends its event log in
    /// its curve's place (`super::pinned_log`).
    BarDays {
        venue: SeriesOrigin,
        source: Option<String>,
        symbol: String,
        interval: BarInterval,
        range: TimestampRange,
    },
    /// `read` (a bar or tick read) of ONE market of a provider's series: answered by the parent store's market
    /// handle (`HistoryStore::in_market`), never from the series that names no market.
    InMarket {
        market: vike_model::Market,
        read: Box<StoreRead>,
    },
    /// `HistoryStore::inventory_of`: the inventory's rows of these kinds and venues. After every older variant, so a
    /// saved run's witnessed reads (`super::witness`) keep each where an earlier build wrote it.
    InventoryOf {
        kinds: Vec<StoreKindId>,
        venues: Vec<SeriesOrigin>,
    },
    /// `HistoryStore::scan_symbol_properties`: one symbol's dated properties records over `range`, the backtest's
    /// dated tick read once a run. Answered as ONE value, `Option<Vec<(i64, SymbolProperties)>>`: `None` is a parent
    /// store that does not serve the scan (a datahub older than the verb), which the child answers as
    /// `HistoryStoreError::Unsupported` and its run asks day by day; a failed read stays a failed frame. LAST, for
    /// [`Self::InventoryOf`]'s reason.
    ScanProperties {
        venue: SeriesOrigin,
        symbol: String,
        range: TimestampRange,
    },
}

impl From<&PlannedRead> for StoreRead {
    /// A read named ahead (`vike_data::HistoryStore::prefetch`), as its verb crosses: the same frame, so the same
    /// cache key.
    fn from(read: &PlannedRead) -> Self {
        match read.clone() {
            PlannedRead::Bars { venue, symbol, interval, range } => {
                Self::LoadBars { venue, symbol, interval, range }
            }
            PlannedRead::BarsSourcedCapped { venue, source, symbol, interval, range, budget } => {
                Self::LoadBarsSourcedCapped { venue, source, symbol, interval, range, budget }
            }
            PlannedRead::ListSeries => Self::ListSeries,
            PlannedRead::Quotes { venue, symbol, range } => {
                Self::ScanQuotes { venue, symbol, range }
            }
            PlannedRead::Trades { venue, symbol, range } => {
                Self::ScanTrades { venue, symbol, range }
            }
            PlannedRead::BookUpdates { venue, symbol, range } => {
                Self::ScanBookUpdates { venue, symbol, range }
            }
        }
    }
}

/// A [`StoreRead::KeptInstruments`] answer: the parent store's two answers, each with its own error, as the trait
/// gives them.
pub(crate) type KeptAnswer = (
    Result<Option<Vec<vike_model::Instrument>>, HistoryStoreError>,
    Result<Option<Vec<vike_model::StockSplit>>, HistoryStoreError>,
);

/// A frame the PARENT writes in answer to one [`ChildFrame::Read`]. `P` is the payload's type: a slice
/// of rows when written, a `Vec` (or the single value) when read.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum ReadAnswerFrame<P> {
    /// A part of a row answer, or the whole of a single-value one.
    Rows(P),
    /// The row answer is complete.
    Done,
    /// The parent's store refused the read: its error itself, variant for variant (`vike_data::HistoryStoreError`'s
    /// serde form), so the child's run sees the error the parent's store gave.
    Failed(HistoryStoreError),
    /// How many rows the parts of a BAR or TICK answer hold, ahead of them (decision 0281's amendments of
    /// 2026-11-19): the child reserves its rows once ([`row_count`]).
    Count(usize),
    /// One part of a BAR or TICK answer, its columns body at `[at, at + len)` of the shared region, in the part's place
    /// (`super::bulk`): the child reads it there, then frees those pages.
    InRegion { at: u64, len: u64 },
}

/// **A list of trades as ONE `bin` of typed columns**, little-endian (the child pipe's form of a run's trades: the
/// module doc): the count (`u64`), then one column per field, every value of it in trade order: the seven floats
/// (`entry_price`, `exit_price`, `size`, `pnl`, `fees`, `mae`, `mfe`) and the two timestamps eight bytes each,
/// `is_long` one byte each, then the SYMBOL DICTIONARY (how many symbols, `u32`; each one's byte length, `u32`; all
/// their UTF-8 bytes, each symbol once in first-seen order) and `symbol` as each trade's index into it (`u16`). Every
/// bit of a float crosses, a NaN's too. Read back REFUSED, never short, unless every length adds up, every symbol is
/// UTF-8 and every index names one.
pub(crate) mod trade_columns {
    use serde::de::{self, Deserializer, Visitor};
    use serde::{Serializer, ser};
    use vike_model::Trade;

    /// The fixed bytes of one trade: nine eight-byte values, a flag and its symbol's index.
    const FIXED: usize = 9 * 8 + 1 + 2;

    pub(crate) fn serialize<S: Serializer>(trades: &[Trade], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(&encode(trades).map_err(ser::Error::custom)?)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Trade>, D::Error> {
        struct Columns;
        impl Visitor<'_> for Columns {
            type Value = Vec<Trade>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a bin of trade columns")
            }
            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Vec<Trade>, E> {
                decode(bytes).map_err(E::custom)
            }
        }
        d.deserialize_bytes(Columns)
    }

    /// `trades` as their columns (this module's doc).
    pub(crate) fn encode(trades: &[Trade]) -> Result<Vec<u8>, String> {
        // Each symbol once, in first-seen order, and each trade's index into that list; a trade on the symbol of the
        // trade before it (every trade of a run of one symbol) is named without a lookup.
        let mut symbols: Vec<&str> = Vec::new();
        let mut index: std::collections::HashMap<&str, u16> = std::collections::HashMap::new();
        let mut at = Vec::with_capacity(trades.len());
        let mut last: Option<(&str, u16)> = None;
        for t in trades {
            let k = match last {
                Some((symbol, k)) if symbol == t.symbol => k,
                _ => {
                    let k = match index.get(t.symbol.as_str()) {
                        Some(k) => *k,
                        None => {
                            let k = u16::try_from(symbols.len())
                                // not-a-refusal: 65,536 symbols in one run's trades is no run's (one build)
                                .map_err(|_| {
                                    format!(
                                        "trades over more than {} symbols",
                                        u16::MAX as usize + 1
                                    )
                                })?;
                            symbols.push(&t.symbol);
                            index.insert(&t.symbol, k);
                            k
                        }
                    };
                    last = Some((&t.symbol, k));
                    k
                }
            };
            at.push(k);
        }
        let text: usize = symbols.iter().map(|s| s.len()).sum();
        let mut out = Vec::with_capacity(8 + trades.len() * FIXED + 4 + symbols.len() * 4 + text);
        out.extend_from_slice(&(trades.len() as u64).to_le_bytes());
        let mut column = |word: fn(&Trade) -> [u8; 8]| {
            trades.iter().for_each(|t| out.extend_from_slice(&word(t)));
        };
        column(|t| t.entry_price.to_le_bytes());
        column(|t| t.exit_price.to_le_bytes());
        column(|t| t.size.to_le_bytes());
        column(|t| t.pnl.to_le_bytes());
        column(|t| t.commissions.to_le_bytes());
        column(|t| t.mae.to_le_bytes());
        column(|t| t.mfe.to_le_bytes());
        column(|t| t.entry_timestamp.to_le_bytes());
        column(|t| t.exit_timestamp.to_le_bytes());
        out.extend(trades.iter().map(|t| u8::from(t.is_long)));
        out.extend_from_slice(&(symbols.len() as u32).to_le_bytes());
        for symbol in &symbols {
            let len = u32::try_from(symbol.len())
                // not-a-refusal: a symbol of 4 GiB is no run's (the pipe between one build's two halves)
                .map_err(|_| format!("a trade's symbol of {} bytes", symbol.len()))?;
            out.extend_from_slice(&len.to_le_bytes());
        }
        symbols.iter().for_each(|s| out.extend_from_slice(s.as_bytes()));
        at.iter().for_each(|k| out.extend_from_slice(&k.to_le_bytes()));
        Ok(out)
    }

    /// The trades [`encode`] wrote into `bytes`, or why `bytes` are not exactly that.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Vec<Trade>, String> {
        let short = || format!("trade columns cut short ({} bytes)", bytes.len());
        // not-a-refusal: garbled columns from the child (one build's other half), the relay's stop
        let garbled =
            || format!("trade columns whose symbols do not add up ({} bytes)", bytes.len());
        let (count, mut rest) = bytes.split_first_chunk::<8>().ok_or_else(short)?;
        let n = usize::try_from(u64::from_le_bytes(*count)).map_err(|_| short())?;
        // Every fixed column and the dictionary's count fit before a column is read.
        if n.checked_mul(FIXED).and_then(|f| f.checked_add(4)).is_none_or(|f| f > rest.len()) {
            return Err(short());
        }
        let [entry, exit, size, pnl, commissions, mae, mfe] =
            std::array::from_fn(|_| words(&mut rest, n));
        let [entry_ts, exit_ts] = std::array::from_fn(|_| words(&mut rest, n));
        let longs = take(&mut rest, n).to_vec();
        let (count, tail) = rest.split_first_chunk::<4>().ok_or_else(short)?;
        rest = tail;
        let d = u32::from_le_bytes(*count) as usize;
        // The dictionary's lengths and every trade's index fit before a length is read.
        if d.checked_mul(4).and_then(|l| l.checked_add(n * 2)).is_none_or(|l| l > rest.len()) {
            return Err(garbled());
        }
        let lens: Vec<usize> = take(&mut rest, d * 4)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|len| u32::from_le_bytes(*len) as usize)
            .collect();
        if lens.iter().try_fold(n * 2, |sum, len| sum.checked_add(*len)) != Some(rest.len()) {
            return Err(garbled());
        }
        let symbols = lens
            .iter()
            .map(|len| {
                std::str::from_utf8(take(&mut rest, *len))
                    .map(str::to_string)
                    // not-a-refusal: garbled columns from the child (one build's other half), the relay's stop
                    .map_err(|e| format!("a trade's symbol is not UTF-8: {e}"))
            })
            .collect::<Result<Vec<String>, String>>()?;
        let at = rest.as_chunks::<2>().0;
        let float = f64::from_le_bytes;
        let int = i64::from_le_bytes;
        (0..n)
            .map(|k| {
                let symbol = symbols
                    .get(usize::from(u16::from_le_bytes(at[k])))
                    // not-a-refusal: garbled columns from the child (one build's other half), the relay's stop
                    .ok_or_else(|| format!("a trade's symbol index names none of {d}"))?
                    .clone();
                Ok(Trade {
                    entry_price: float(entry[k]),
                    exit_price: float(exit[k]),
                    size: float(size[k]),
                    pnl: float(pnl[k]),
                    commissions: float(commissions[k]),
                    entry_timestamp: int(entry_ts[k]),
                    exit_timestamp: int(exit_ts[k]),
                    symbol,
                    mae: float(mae[k]),
                    mfe: float(mfe[k]),
                    is_long: longs[k] != 0,
                })
            })
            .collect()
    }

    /// The first `len` bytes of `rest`, which then starts after them. The caller checked they are there.
    fn take<'a>(rest: &mut &'a [u8], len: usize) -> &'a [u8] {
        let (head, tail) = rest.split_at(len);
        *rest = tail;
        head
    }

    /// One column of `n` eight-byte values off the front of `rest`.
    fn words(rest: &mut &[u8], n: usize) -> Vec<[u8; 8]> {
        take(rest, n * 8).as_chunks::<8>().0.to_vec()
    }
}

/// **An event log over the child pipe**: its recipe as itself, its events as ONE `bin` (their serde default is a list
/// of integers, one msgpack value a byte): `crate::run_summary::HeldLog`'s and the saved run's
/// (`crate::backtesthub_server::saved_run::StudioRun`), which cross nowhere else.
pub(crate) mod log_events {
    use serde::de::{self, Deserializer, Visitor};
    use serde::{Deserialize, Serialize, Serializer};
    use vike_backtest::run::equity_log::{EquityLog, EquityLogRecipe};

    /// Bytes written as a `bin`.
    struct Bin<'a>(&'a [u8]);

    impl Serialize for Bin<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0)
        }
    }

    /// Bytes read from a `bin`.
    struct Buf(Vec<u8>);

    impl<'de> Deserialize<'de> for Buf {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct Bytes;
            impl Visitor<'_> for Bytes {
                type Value = Buf;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("an event log's bytes")
                }
                fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Buf, E> {
                    Ok(Buf(bytes.to_vec()))
                }
                fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<Buf, E> {
                    Ok(Buf(bytes))
                }
            }
            d.deserialize_byte_buf(Bytes)
        }
    }

    pub(crate) fn serialize<S: Serializer>(log: &EquityLog, s: S) -> Result<S::Ok, S::Error> {
        (&log.recipe, Bin(&log.events)).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<EquityLog, D::Error> {
        let (recipe, Buf(events)) = <(EquityLogRecipe, Buf)>::deserialize(d)?;
        Ok(EquityLog { recipe, events })
    }

    /// The same for an optional log.
    pub(crate) mod option {
        use serde::{Deserialize, Deserializer, Serialize, Serializer};
        use vike_backtest::run::equity_log::{EquityLog, EquityLogRecipe};

        use super::{Bin, Buf};

        pub(crate) fn serialize<S: Serializer>(
            log: &Option<EquityLog>,
            s: S,
        ) -> Result<S::Ok, S::Error> {
            log.as_ref().map(|log| (&log.recipe, Bin(&log.events))).serialize(s)
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            d: D,
        ) -> Result<Option<EquityLog>, D::Error> {
            let log = Option::<(EquityLogRecipe, Buf)>::deserialize(d)?;
            Ok(log.map(|(recipe, Buf(events))| EquityLog { recipe, events }))
        }
    }
}

#[cfg(test)]
mod trade_columns_tests {
    use vike_model::Trade;

    use super::trade_columns::{decode, encode};

    fn trade(i: i64, symbol: &str) -> Trade {
        Trade {
            entry_price: 100.0 + i as f64,
            exit_price: if i == 1 { f64::NAN } else { 101.5 },
            size: -0.25,
            pnl: f64::NEG_INFINITY,
            commissions: 0.0,
            entry_timestamp: i,
            exit_timestamp: i64::MAX - i,
            symbol: symbol.to_string(),
            mae: -0.0,
            mfe: 0.125,
            is_long: i % 2 == 0,
        }
    }

    /// Every field of every trade comes back to the bit (a NaN, a negative zero, an infinity, a symbol that is not
    /// ASCII, an empty one), and a list of none is a count and an empty dictionary.
    #[test]
    fn trades_come_back_to_the_bit() {
        let trades = vec![trade(0, "BTCUSDT"), trade(1, ""), trade(2, "ÉUR/€")];
        let back = decode(&encode(&trades).expect("encode")).expect("decode");
        assert_eq!(format!("{back:?}"), format!("{trades:?}"));
        let bits = |t: &[Trade]| {
            t.iter().map(|t| (t.exit_price.to_bits(), t.mae.to_bits())).collect::<Vec<_>>()
        };
        assert_eq!(bits(&back), bits(&trades));
        assert_eq!(
            encode(&[]).expect("encode"),
            [0_u8; 12],
            "a count of none and an empty dictionary"
        );
        assert!(decode(&encode(&[]).expect("encode")).expect("decode").is_empty());
    }

    /// **Each symbol crosses ONCE** (P10 of the backtest-plane spec): a hundred trades over two symbols carry two
    /// symbols' bytes and a `u16` each, in place of a length and the text per trade, and come back in trade order.
    #[test]
    fn a_symbol_crosses_once_and_each_trade_names_it_by_index() {
        let trades: Vec<Trade> =
            (0..100).map(|i| trade(i, if i % 3 == 0 { "ETHUSDT" } else { "BTCUSDT" })).collect();
        let bytes = encode(&trades).expect("encode");
        assert_eq!(
            bytes.len(),
            8 + 100 * (9 * 8 + 1 + 2) + 4 + 2 * 4 + 14,
            "two symbols' bytes, once"
        );
        let back = decode(&bytes).expect("decode");
        let symbols = |t: &[Trade]| t.iter().map(|t| t.symbol.clone()).collect::<Vec<_>>();
        assert_eq!(symbols(&back), symbols(&trades));
    }

    /// **A part written from BORROWED trades is the frame's own bytes** (`super::HeldTradesOut`), positional as the
    /// pipe writes it and named, and reads back as `ChildFrame::HeldTrades`, every trade in its order.
    #[test]
    fn a_borrowed_part_writes_the_frames_own_bytes() {
        use vike_hub_protocol::child_pipe::{read_message, write_message, write_message_named};

        use super::{ChildFrame, HeldTradesOut};
        let trades = vec![trade(0, "BTCUSDT"), trade(1, "ETHUSDT"), trade(2, "BTCUSDT")];
        let (mut owned, mut borrowed) = (Vec::new(), Vec::new());
        write_message(&mut owned, &ChildFrame::HeldTrades(trades.clone())).expect("owned");
        write_message(&mut borrowed, &HeldTradesOut::HeldTrades(&trades)).expect("borrowed");
        assert_eq!(borrowed, owned, "positional");
        let (mut owned, mut named) = (Vec::new(), Vec::new());
        write_message_named(&mut owned, &ChildFrame::HeldTrades(trades.clone())).expect("owned");
        write_message_named(&mut named, &HeldTradesOut::HeldTrades(&trades)).expect("borrowed");
        assert_eq!(named, owned, "named");
        let Ok(ChildFrame::HeldTrades(back)) = read_message::<_, ChildFrame>(&mut &borrowed[..])
        else {
            panic!("the part reads back as the frame");
        };
        assert_eq!(format!("{back:?}"), format!("{trades:?}"));
    }

    /// Columns cut short, with symbols that do not add up, with a symbol that is not UTF-8 or with an index that names
    /// no symbol are refused, never read short.
    #[test]
    fn columns_that_do_not_add_up_are_refused() {
        let good = encode(&[trade(0, "BTC"), trade(1, "ETH")]).expect("encode");
        assert!(decode(&good).is_ok(), "the control");
        assert!(decode(&good[..good.len() - 1]).is_err(), "an index byte short");
        assert!(decode(&good[..40]).is_err(), "cut inside the columns");
        assert!(decode(&[]).is_err(), "no count");
        let mut longer = good.clone();
        longer.push(b'X');
        assert!(decode(&longer).is_err(), "a byte past the indices");
        let mut huge = good.clone();
        huge[..8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(decode(&huge).is_err(), "a count past the bytes");
        // The layout of two trades: 8 + 2 x 73 column bytes, the dictionary's count, two lengths, `BTCETH`, two indices.
        let (dictionary, text, indices) = (8 + 2 * 73, 8 + 2 * 73 + 4 + 8, good.len() - 4);
        let mut more_symbols = good.clone();
        more_symbols[dictionary..dictionary + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&more_symbols).is_err(), "a dictionary past the bytes");
        let mut not_text = good.clone();
        not_text[text] = 0xff;
        assert!(decode(&not_text).is_err(), "a symbol that is not UTF-8");
        let mut no_such = good;
        no_such[indices..indices + 2].copy_from_slice(&2_u16.to_le_bytes());
        assert!(decode(&no_such).is_err(), "an index that names no symbol");
    }
}

#[cfg(test)]
mod store_read_key_tests {
    use std::collections::HashMap;

    use vike_data::{SeriesId, TimestampRange};
    use vike_marketdata::interval::BarInterval;
    use vike_model::{Market, SeriesOrigin, Venue};

    use super::StoreRead;

    /// The cache key the child's read cache had, kept as the oracle: the frame a read crosses as, spelled.
    fn spelled(read: &StoreRead) -> String {
        serde_json::to_string(read).expect("a read spells")
    }

    /// **Two reads are one cache key exactly when their frames are one text**: over reads that differ in one field at a
    /// time (the venue, a symbol, `60s` against `1m`, a bound, a budget, the verb, a market around a read, the venues
    /// asked), `==` agrees with the spelled frames pair by pair, and a map keyed by the read holds one slot per text.
    #[test]
    fn two_reads_are_one_key_exactly_when_their_frames_are_one_text() {
        let binance = SeriesOrigin::venue(Venue::Binance);
        let series = |interval: &str| -> SeriesId {
            serde_json::from_value(serde_json::json!({
                "kind": "bar", "venue": "binance", "symbol": "BTCUSDT", "interval": interval,
                "group": null, "source": "klines",
            }))
            .expect("a series id")
        };
        let bars = |symbol: &str, interval: &str, range| StoreRead::LoadBars {
            venue: binance,
            symbol: symbol.to_string(),
            interval: BarInterval::from_word(interval).expect("an interval"),
            range,
        };
        let day = TimestampRange::of(0, 86_399_999);
        let reads = vec![
            bars("BTCUSDT", "1m", day),
            bars("BTCUSDT", "1m", day),
            bars("BTCUSDT", "60s", day),
            bars("ETHUSDT", "1m", day),
            bars("BTCUSDT", "1m", TimestampRange { start: Some(0), end: None }),
            bars("BTCUSDT", "1m", TimestampRange::all()),
            StoreRead::LoadBars {
                venue: SeriesOrigin::venue(Venue::Bybit),
                symbol: "BTCUSDT".into(),
                interval: BarInterval::from_word("1m").expect("an interval"),
                range: day,
            },
            StoreRead::LoadBarsSourcedCapped {
                venue: binance,
                source: "lane".into(),
                symbol: "BTCUSDT".into(),
                interval: BarInterval::from_word("1m").expect("an interval"),
                range: day,
                budget: None,
            },
            StoreRead::LoadBarsSourcedCapped {
                venue: binance,
                source: "lane".into(),
                symbol: "BTCUSDT".into(),
                interval: BarInterval::from_word("1m").expect("an interval"),
                range: day,
                budget: Some(10),
            },
            StoreRead::ScanQuotes { venue: binance, symbol: "BTCUSDT".into(), range: day },
            StoreRead::ScanTrades { venue: binance, symbol: "BTCUSDT".into(), range: day },
            StoreRead::InMarket {
                market: Market::Venue(Venue::Binance),
                read: Box::new(bars("BTCUSDT", "1m", day)),
            },
            StoreRead::InMarket {
                market: Market::Venue(Venue::Binance),
                read: Box::new(bars("BTCUSDT", "60s", day)),
            },
            StoreRead::InMarket {
                market: Market::Venue(Venue::Bybit),
                read: Box::new(bars("BTCUSDT", "1m", day)),
            },
            StoreRead::KeptInstruments { venues: None, names: Vec::new() },
            StoreRead::KeptInstruments { venues: Some(vec![binance]), names: Vec::new() },
            StoreRead::KeptInstruments { venues: Some(Vec::new()), names: Vec::new() },
            StoreRead::KeptInstruments {
                venues: Some(vec![binance]),
                names: vec![vike_data::KeptNames {
                    venue: binance,
                    names: vec!["BTCUSDT.P".into()],
                }],
            },
            StoreRead::ListSeries,
            StoreRead::Inventory,
            StoreRead::SeriesGaps(series("1m")),
            StoreRead::SeriesGaps(series("60s")),
            StoreRead::SeriesFacts(series("1m")),
            StoreRead::TradeOrdinal { venue: binance, symbol: "BTCUSDT".into(), at: 7 },
            StoreRead::TradeOrdinal { venue: binance, symbol: "BTCUSDT".into(), at: 8 },
        ];
        for a in &reads {
            for b in &reads {
                assert_eq!(a == b, spelled(a) == spelled(b), "{a:?} against {b:?}");
            }
        }
        let keyed: HashMap<StoreRead, usize> =
            reads.iter().enumerate().map(|(n, read)| (read.clone(), n)).collect();
        let mut texts: Vec<String> = reads.iter().map(spelled).collect();
        texts.sort();
        texts.dedup();
        assert_eq!(keyed.len(), texts.len(), "one slot per text");
        assert_eq!(keyed.len(), reads.len() - 1, "the one repeat read is one slot");
    }
}
