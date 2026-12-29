//! The vike-datahub wire protocol: length-prefixed `serde_json` frames over a blocking
//! `std::net` byte stream, and the request/response schema that rides them.
//!
//! # Framing
//!
//! One frame is a big-endian `u32` byte length followed by exactly that many bytes of UTF-8 JSON, with ONE
//! exception: a range read that set `columns` is answered by a binary columns body, a [`Request::LoadBars`]
//! ([`BAR_COLUMNS_MAGIC`], [`FEATURE_BAR_COLUMNS`]; decision 0107's amendment of 2026-11-18) or a range scan
//! ([`ColumnsMagic`], [`FEATURE_TICK_COLUMNS`] and [`FEATURE_SCAN_COLUMNS`]), which a reader tells from a refusal by
//! its first byte.
//!
//! **Msgpack, and LZ4 on top, by the client's choice**
//! ([`FEATURE_WIRE_MSGPACK`](vike_hub_protocol::features::FEATURE_WIRE_MSGPACK), the owner's "JSON only at the
//! edges" of 2026-11-19): every body may instead be `rmp_serde`'s NAMED encoding of the same value, or that in one
//! LZ4 block (`vike_hub_protocol::frame`'s `BodyCodec`: each form is named by its first bytes, so [`read_frame`]
//! reads all three). A client writes msgpack only to a server that advertises it, and the server answers each
//! request, and every frame of the stream a request opens, in the form the request came in ([`write_reply_as`]);
//! the handshake is JSON always. The columns keep their own body.
//!
//! [`write_frame`] serializes a value, writes the length prefix, writes the bytes, and flushes;
//! [`read_frame`] reads the 4-byte length, bounds-checks it against [`MAX_FRAME_LEN`] (so a hostile
//! or corrupt peer cannot make us pre-allocate an unbounded buffer and OOM), then reads and decodes
//! the body. serde/JSON errors map to [`std::io::Error`] so a caller has ONE error channel. No
//! codec crate and no async runtime: the workspace `deny.toml` bans a second transport stack, so
//! the transport is bare `std::net` + `serde_json`.
//!
//! # Compute-to-data contract
//!
//! A client ships a small query next to where the data lives and gets back a compact ANSWER, never a
//! raw upstream data slice. The verbs that RUN something are the backtesthub's own protocol
//! (`vike_backtesthub_client::proto`), and a client that sends one here is told where to go: the frame
//! does not decode into this [`Request`], and the daemon answers `vike_hub_protocol::plane`'s named
//! refusal rather than a parse failure.
//!
//! - The READ verbs ([`Request::LoadBars`], [`Request::ScanQuotes`], [`Request::ScanTrades`],
//!   [`Request::PropertiesAsOf`] and their siblings) mirror the [`vike_data::HistoryStore`] read
//!   methods and return the exact typed `vike-model` result. They are the
//!   [`HistoryStoreDatahub`](crate::remote::HistoryStoreDatahub) seam: a chart's bars ARE the answer,
//!   bounded by the query rather than the whole store.
//!
//! # Protocol version and the decode-vs-drop contract
//!
//! A client opens with `vike_hub_protocol::handshake`'s `Hello`, the handshake every hub shares and this
//! schema carries no copy of (decision 0288's amendment of 2026-11-21); the server's `Welcome` carries ITS
//! [`PROTO_VERSION`] and the served-verb `features`, and the CLIENT fails loudly, naming BOTH
//! numbers, on a mismatch. An additive verb never moves the version: it is negotiated by a
//! `features` string such as [`FEATURE_BACKFILL`]
//! (`docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`).
//! A KEYED server requires the handshake before any verb; a key-less one (a test's) answers `Hello` and
//! serves every verb without it (`vike_datahub::server`'s module doc).
//!
//! **Decode-vs-drop.** Reading a frame and DECODING it are split: [`read_frame_raw`] returns the
//! framed body bytes (behind the same OOM guard) WITHOUT decoding, and [`read_frame`] is that plus
//! `serde_json::from_slice`. A server MUST use the raw read so a well-framed body that fails to
//! decode into a known [`Request`] variant (an unknown verb from a newer client) is answered with
//! [`Response::Error`] and the connection SURVIVES. A decode error is a bad *request*, not a bad
//! *connection*; fusing decode into the read makes the two indistinguishable.
//!
//! [`read_frame`]: vike_hub_protocol::frame::read_frame
//! [`read_frame_raw`]: vike_hub_protocol::frame::read_frame_raw
//! [`write_frame`]: vike_hub_protocol::frame::write_frame
//! [`write_reply_as`]: vike_hub_protocol::frame::write_reply_as

use serde::{Deserialize, Serialize};
use vike_data::{
    BarDay, ChainRow, CohortRow, ExecFillRow, ExecForecastRow, ExecOrderRow, ExecutionSeries,
    FinancialFactRow, InstitutionalHoldingRow, InstrumentCoverage, SeriesCoverage, SeriesId,
    TextRow, TextScoreRow,
};
use vike_marketdata::PerpMetric;

// The removal vocabulary [`Request::DeleteSeries`] and its reply carry is `vike_data::store::removal`'s, never
// restated as DTOs here, and the `--produced-by` validator both ends share is
// `vike_data::store::store_kind::resolve_produced_by`: each is named at that one path by every caller and not
// re-exported here (one name, the owner's "do all 10" of 2026-11-22).
use vike_data::store::removal::{RemovalOutcome, RemovalPlan, SeriesSelector};
use vike_marketdata::{Bar, L2BookUpdate, TickQuote, TickTrade};
use vike_model::StoreKindId;
use vike_model::{EquitySample, Market, SeriesOrigin, SymbolProperties};

// The capability ceiling the strategy-lane verbs' docs name, from the shared `vike_hub_protocol::auth`; named
// at that path by every caller, never re-exported through either hub protocol.
#[cfg(doc)]
use vike_hub_protocol::auth::Scope;

// The FRAME CODEC is `vike_hub_protocol::frame`'s, below both hub protocols
// (`docs/decisions/0107-the-node-protocol-substrate-is-a-crate-below-both-clients.md`), and every caller names it
// at that path: this module re-exports none of it (one name, the owner's "do all 10" of 2026-11-22).
use vike_hub_protocol::frame::MAX_FRAME_LEN;

mod bar_columns;
mod features;
mod kept_rows;
mod verbs;

pub use bar_columns::{
    BAR_COLUMNS, BAR_COLUMNS_LZ4_MAGIC, BAR_COLUMNS_MAGIC, BOOK_UPDATE_COLUMNS, BarColumnsBody,
    CHAIN_COLUMNS, COHORT_COLUMNS, COLUMNS_EMPTY_LEN, ColumnRow, ColumnsMagic, DEPTH_COLUMNS,
    EQUITY_COLUMNS, EXECUTION_FILL_COLUMNS, EXECUTION_ORDER_COLUMNS, FINANCIAL_FACT_COLUMNS,
    FORECAST_COLUMNS, INSTITUTIONAL_HOLDING_COLUMNS, MAX_COLUMN_WORDS, MAX_TEXT_COLUMNS,
    PERP_METRIC_COLUMNS, QUOTE_COLUMNS, TEXT_COLUMNS, TEXT_SCORE_COLUMNS, TRADE_COLUMNS,
    columns_empty_len, columns_len, columns_row_len, compress_columns, decode_bar_columns_into,
    decode_columns_into, encode_bar_columns_into, encode_columns_into,
};
// A line of its own, so the sorted list above is not re-flowed for two names.
pub use bar_columns::{
    check_columns, columns_rows, columns_word, plain_columns, splice_columns_into,
    splice_columns_within,
};
pub use features::{
    FEATURE_ARCHIVE_FETCH, FEATURE_ARCHIVE_IMPORT, FEATURE_BACKFILL, FEATURE_BACKFILL_CANCEL,
    FEATURE_BACKFILL_FUNDING, FEATURE_BACKFILL_MARKET_RULES, FEATURE_BACKFILL_OPTION_TRADES,
    FEATURE_BACKFILL_VENDORS, FEATURE_BAR_COLUMNS, FEATURE_BAR_SOURCE, FEATURE_BUILD_PREFIX,
    FEATURE_COVERAGE, FEATURE_CREDENTIALS_CHANGED, FEATURE_CSV_COLUMNS, FEATURE_CSV_UPLOAD,
    FEATURE_DELETE_SERIES, FEATURE_EXECUTION_SERIES, FEATURE_EXECUTION_STREAM,
    FEATURE_EXECUTIONS_RECORDED, FEATURE_FORECASTS, FEATURE_FUNDING_HISTORY, FEATURE_GATEWAY_LINKS,
    FEATURE_HISTORY_CHANNELS, FEATURE_IMPORT_EXEC_FILLS, FEATURE_IMPORT_FORMAT_PREFIX,
    FEATURE_IMPORT_REPLACE_HOLED, FEATURE_INPUT_BARS, FEATURE_INSTRUMENT_LISTS,
    FEATURE_LIVE_FAMILY_TOKENS, FEATURE_MARKET_DATA, FEATURE_MARKET_DATA_LANE_QUOTES,
    FEATURE_OPERATOR_INSTRUMENTS, FEATURE_OPTIONS_CHAIN, FEATURE_OPTIONS_REFRESH,
    FEATURE_REC_VENUE_PREFIX, FEATURE_SCAN_BOOK_UPDATES, FEATURE_SCAN_CHAIN, FEATURE_SCAN_COHORT,
    FEATURE_SCAN_DEPTH, FEATURE_SCAN_EQUITY, FEATURE_SCAN_EXECUTION_FILLS,
    FEATURE_SCAN_EXECUTION_FILLS_RANGE, FEATURE_SCAN_EXECUTION_ORDERS, FEATURE_SCAN_FORECASTS,
    FEATURE_SCAN_LIMIT, FEATURE_SCAN_PERP_METRICS, FEATURE_SCAN_SEC_TABLES,
    FEATURE_SCAN_TEXT_SCORES, FEATURE_SCAN_TEXTS, FEATURE_SEED_CLASS, FEATURE_SEED_SERIES,
    FEATURE_SERIES_DAYS, FEATURE_SERIES_FACTS, FEATURE_SOURCE, FEATURE_SPLIT_WARNINGS,
    FEATURE_STRATEGY_LANE, FEATURE_STRATEGY_LANE_BARS, FEATURE_STRATEGY_LANE_BOOK,
    FEATURE_STRATEGY_LANE_QUOTES, FEATURE_STRATEGY_LANE_TICKS, FEATURE_STRATEGY_VENUE_PREFIX,
    FEATURE_STREAM_BAR_FILL, FEATURE_STREAM_CLASS, FEATURE_STREAM_FUNDING, FEATURE_SYMBOL_FACTS,
    FEATURE_SYMBOL_SETS, FEATURE_TOOL_FEEDS, FEATURE_VENUE_CATALOG, advertised_build,
    advertised_import_formats, advertised_rec_venues, advertised_strategy_venues, build_feature,
    import_format_feature, rec_venue_feature, strategy_venue_feature,
};
// A line of its own, so the sorted list above is not re-flowed for one name.
pub use features::FEATURE_BAR_RESAMPLE;
pub use features::FEATURE_INPUT_BAR_COLUMNS;
pub use features::FEATURE_INSTRUMENT_LISTS_OF_VENUES;
pub use features::FEATURE_INVENTORY_OF;
pub use features::FEATURE_KEPT_ROWS_STAMPED;
pub use features::FEATURE_MARKET_READS;
pub use features::FEATURE_PERP_METRICS;
pub use features::FEATURE_SCAN_COLUMNS;
pub use features::FEATURE_SCAN_PROPERTIES;
pub use features::FEATURE_SERIES_DAYS_KINDS;
pub use features::FEATURE_TICK_COLUMNS;
pub use features::FEATURE_TRADE_ORDINAL;
pub use kept_rows::{
    KEPT_NAMES_ASKED_MAX, KEPT_ROWS_MAGIC, KeptRowsOfVenue, decode_kept_rows, encode_kept_rows,
    join_msgpack_arrays, kept_msgpack,
};
pub use verbs::{
    command_roles, reply_wait, request_kind, required_scope, row_read_verb, writes_under_read_scope,
};

/// The datahub wire protocol version, negotiated by the `Hello` / `Welcome`
/// handshake (`vike_hub_protocol::handshake`): the client fails the connection with a legible, both-numbers error on a mismatch (see
/// `DatahubClient::connect`). It changes ONLY for a change an old peer cannot DECODE; an additive
/// verb, field or advertisement is negotiated by a `Welcome.features` string instead
/// (`docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`).
///
/// - `1` — Hello/Ping/`RunBacktest` + the four read verbs.
/// - `2` — `RunSlice` + `RunResult`.
/// - `3` — `RunSweep` / `RunWalkforward` + their results.
/// - `4` — [`Request::ListSeries`] / [`Request::Inventory`] / [`Request::SeriesGaps`] + answers.
/// - `5` — `ListStrategies` + `Strategies`.
/// - `6` — the OPTIONAL `params` field on `RunSweep` / `RunWalkforward`.
/// - `7` — `RunSweepProfile` / `RunWalkforwardProfile` + their reports.
/// - still `7`, each negotiated per decision 0112: `Backfill` (+ funding), `Coverage`, `Auth`,
///   `MarketDataSubscribe`/`MarketDataUpdate` (+ `market_data_venue=`), `rec_venue=`, `ImportArchive` (+ `import_format=`),
///   `ListBackfills`/`CancelBackfill`, `HistoryChannels`, and every later `FEATURE_*` verb.
///
/// The `Run*` verbs named above left this schema with no change of byte when the backtesthub got its
/// own client (decision 0252): they ride `vike_backtesthub_client::proto`, under the same number.
/// - `8` — the phase-4 renames the owner ruled (P4.5c): the strategy-lane verbs (`Strat*` is
///   `Strategy*`), `GwStatus` is `GatewayStatus`, and every renamed field key. A peer from before them could not decode those frames, so the number
///   steps and an old peer is refused at the handshake, naming both numbers (`client.rs`'s
///   `a_daemon_from_before_the_phase_four_renames_is_refused_at_the_handshake`).
/// - `9` — a bar carries prices only (decision 0328, sdk-15): `vike_marketdata::Bar` lost `funding`, `bid` and
///   `ask`, so a bar's JSON, its positional msgpack and its bar columns ([`BAR_COLUMNS`]: six words, no flags)
///   changed shape, and [`Request::StrategyFundingHistory`] answers [`Response::PerpMetrics`] where it answered
///   bars. An old peer could not decode them.
/// - `10` — numbers, not text, on every datahub wire between our processes (the owner's rule of 2026-12-02, his yes of
///   2026-12-16): in a msgpack body an enum's tag and a closed vocabulary's word (a venue, a bar interval, a lane, a
///   store kind) cross as their codes (`vike_hub_protocol::wire_code`), the JSON a page and a golden read keeping its
///   words; the execution stream declares its names once per connection; the strategy lane's tube carries every
///   frame tag and vocabulary (a bar's interval, a lane, a class, a book kind) as its code, leaves a key's own name
///   out of a frame, and writes its ticks keyed and binary with no ask (`stream_binary_ticks` and
///   `stream_keyed_ticks` retired: decision 0167's amendment of 2026-12-16). An old peer could not decode them.
/// - `11` — the shared blocks carry numbers too (the owner's «yes do all», 2026-12-18), in a msgpack body only: a
///   refusal frame's catalog id is its number (`vike_hub_protocol::catalog_id`), a daemon's word and its facts' names
///   are codes (`vike_hub_protocol::status`'s `DAEMONS`, `FACTS`), an error's param kind is its code (`[code, value]`,
///   `vike_errors`), the catalog rows' enums are their places and their venue its code (`vike_model::lease_codes`'
///   `binary_coded_enum!`), an equity series is its kind and numbers, and the strategy lane's subscribe refusal
///   carries its id beside its text. The JSON a page and a golden read is unchanged. An old peer could not decode them.
/// - `12` — the strategy lane's tube carries the datahub's grid push (decision 0337):
///   `vike_market_stream::wire::StreamDown::GridMoved`, sent with no ask on every session of a venue whose kept list
///   the datahub wrote, which an older tradehub's reader could not decode (it would end the session on it).
/// - `13` — a trade's charge is «commission» (the owner's rule of 2026-12-23, journal format 50): the execution
///   stream's report carries `commission_correction` (where `fee_correction`). Its records are written with their field
///   names, so an older datahub would read the key as absent and record a correction as none: a renamed key is a change
///   an old peer cannot decode (decision 0112's verdict 1, the step P4.5c's renames took).
pub const PROTO_VERSION: u32 = 13;

// ---- The STRATEGY LANE's shared vocabulary (wave 2, W5) ------------------------------------------------
//
// The lane is the datahub's `StrategyOpen` / `StrategyOpened` pair followed by the TUBE's frames
// (`vike_market_stream::wire`), in the shape of the gatewayhub's `DataOpen` / `DataOpened`: the open
// reply is the last positional frame its socket carries. These are the numbers BOTH ends need - the
// frame ceilings, the symbol guard, the heartbeat range - stated once here, in the lower crate, and
// read by the server (`vike-datahub`, which adds its own POLICY numbers beside them) and by the
// strategy lane's client. Nothing here is a negotiated value except the heartbeat, which the open
// reply STATES, so a period needs no compile-time agreement between independently deployed binaries.

/// The longest frame a post-auth CLIENT sends on a strategy-lane socket: a `Sub`, an `Unsubscribe`, a
/// `Delivery`, a `Ping`. A few hundred bytes each, so 16 KiB leaves a symbol at its guard plenty of
/// room and lets no authenticated peer make the daemon allocate more per frame.
pub const STRATEGY_LANE_UP_FRAME_CEILING_BYTES: u32 = 16 * 1024;

/// How many price levels a folded book on this lane may carry: the pump's REST seed is a thousand a
/// side, and a depth lane's levels are clamped to the same number.
pub const STRATEGY_LANE_BOOK_LEVELS_CEILING: usize = 1000;

/// The most JSON bytes one price level takes on the wire, `[price,size]` at serde's widest: a
/// seventeen-digit price and size with their exponents, with room. Re-measured by
/// `crates/vike-datahub/src/strat/limits.rs`'s tests against a real book.
pub const STRATEGY_LANE_WORST_LEVEL_JSON_BYTES: usize = 48;

/// The longest frame the daemon sends on a strategy-lane socket, and the one the client reads under:
/// a book of [`STRATEGY_LANE_BOOK_LEVELS_CEILING`] levels a side plus its envelope. A longer frame is refused by
/// the WRITER before its first byte and disclosed as a hole, never sent (the client would read it as a
/// framing fault that kills the session). The one exception is a `Seed` (a REST warm-up of up to a
/// thousand bars, about 150 KB), which the writer cuts to its newest bars that fit
/// (`vike_market_stream::writer`'s module doc).
pub const STRATEGY_LANE_FRAME_CEILING_BYTES: u32 = 128 * 1024;

/// The longest symbol a strategy-lane client frames, in bytes: a FRAMING guard, as the
/// market-data lane's `MARKET_DATA_MAX_SYMBOL_BYTES` is not (that one is derived). A Polymarket token id is 78.
pub const STRATEGY_LANE_MAX_SYMBOL_BYTES: usize = 256;

/// The default strategy-lane heartbeat period: the daemon writes a `Heartbeat` after this much silence.
/// The client never assumes it - it reads the period from [`Response::StrategyOpened`] - and arms
/// `max(STRATEGY_LANE_READ_FLOOR, 3 x heartbeat_ms)`.
pub const STRATEGY_LANE_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(5);

/// The shortest period a daemon may state (half a second): below it a quiet lane would write
/// continuously for no liveness gain. A stated period under this is clamped UP by the client.
pub const STRATEGY_LANE_HEARTBEAT_MIN: std::time::Duration = std::time::Duration::from_millis(500);

/// The longest period a daemon may state (fifteen seconds): above it the client's three-period deadline
/// stops being a liveness signal for a feed whose silence is a `Disconnected` for the dead-man. A stated
/// period over this is clamped DOWN by the client.
pub const STRATEGY_LANE_HEARTBEAT_MAX: std::time::Duration = std::time::Duration::from_secs(15);

/// The client's read-deadline FLOOR on a strategy-lane stream: three default heartbeats. A floor, not
/// the contract: the deadline is `max(STRATEGY_LANE_READ_FLOOR, 3 x StrategyOpened.heartbeat_ms)`.
pub const STRATEGY_LANE_READ_FLOOR: std::time::Duration =
    std::time::Duration::from_secs(3 * STRATEGY_LANE_HEARTBEAT.as_secs());

/// The most bars ONE resampled [`Request::LoadBars`] (`resample_to`) answers: the windows of `to` its
/// range touches, counted before anything is read and refused by name above this. A chart asks for at
/// most a few thousand (a view's candles); 20,000 resampled bars are about 5 MB of JSON at their widest,
/// so a reply under it always fits [`MAX_FRAME_LEN`] (the assert below).
pub const RESAMPLED_BARS_CEILING: usize = 20_000;

const _: () = assert!(
    RESAMPLED_BARS_CEILING * 512 <= MAX_FRAME_LEN as usize,
    "a resampled bar (no symbol) is far under 512 bytes of JSON, so a whole \
     resampled reply must fit one frame"
);

/// The most records ONE [`Request::ScanProperties`] answers, refused by name above it (it has no `limit`, so it is
/// answered whole or not at all). A recorder lands at most one record a symbol a UTC day
/// (`HistoryStore::append_symbol_properties`' commit key), so this is some 54 years of one symbol, and a backtest's
/// window holds a few hundred.
pub const PROPERTIES_SCAN_CEILING: usize = 20_000;

const _: () = assert!(
    PROPERTIES_SCAN_CEILING * 2048 <= MAX_FRAME_LEN as usize,
    "a properties record with its timestamp is far under 2 KB of JSON, so a whole scan's reply must fit one frame"
);

/// The most RANGE reads (a bar or tick page) the datahub serves ONE client at once; its next one waits
/// for a place. The server's gate holds this beside its own memory bound, `RANGE_READS_IN_FLIGHT`
/// places for every client together (`vike-datahub`'s `server::limits`), which must stay above it so
/// another client always finds a place. Here, in the client crate, because a client that reads in
/// parallel sizes its fan-out by it: more reads than this in flight only queue on the server.
pub const RANGE_READS_PER_CLIENT: usize = 3;

const _: () = assert!(RANGE_READS_PER_CLIENT > 0, "one client must get a range read");

const _: () = assert!(
    STRATEGY_LANE_UP_FRAME_CEILING_BYTES > 0 && STRATEGY_LANE_UP_FRAME_CEILING_BYTES <= 1024 * 1024,
    "STRATEGY_LANE_UP_FRAME_CEILING_BYTES must stay far under MAX_FRAME_LEN: nothing a client sends here is \
     large, and an authenticated peer must not be able to name a large allocation"
);
const _: () = assert!(
    STRATEGY_LANE_FRAME_CEILING_BYTES <= MAX_FRAME_LEN
        && 2 * STRATEGY_LANE_BOOK_LEVELS_CEILING * STRATEGY_LANE_WORST_LEVEL_JSON_BYTES + 4096
            <= STRATEGY_LANE_FRAME_CEILING_BYTES as usize,
    "a full book (levels a side at the widest level) plus its envelope must fit the strategy lane's \
     frame ceiling, which must itself fit MAX_FRAME_LEN"
);
const _: () = assert!(
    STRATEGY_LANE_HEARTBEAT_MIN.as_millis() > 0
        && STRATEGY_LANE_HEARTBEAT_MIN.as_millis() <= STRATEGY_LANE_HEARTBEAT.as_millis()
        && STRATEGY_LANE_HEARTBEAT.as_millis() <= STRATEGY_LANE_HEARTBEAT_MAX.as_millis()
        && STRATEGY_LANE_HEARTBEAT_MAX.as_secs() <= 15,
    "the default heartbeat must sit inside the range a daemon may state, and the longest period must \
     stay short: the client's deadline is three periods and a silent lane is a Disconnected for the \
     dead-man"
);
const _: () = assert!(
    STRATEGY_LANE_READ_FLOOR.as_millis() >= 2 * STRATEGY_LANE_HEARTBEAT.as_millis(),
    "the read floor must allow at least TWO missed heartbeats"
);

// ---- The EXECUTION STREAM's shared vocabulary (package 2) ---------------------------------------------
//
// The stream is `ExecutionStreamOpen` / `ExecutionStreamOpened` followed by `crate::execution_stream`'s frames,
// the strategy lane's shape. These are the numbers BOTH ends need, stated once here; the datahub's POLICY
// numbers (how often it flushes, how long it retries) are its own.

/// The most records one [`crate::execution_stream::ExecutionStreamUp::Records`] frame carries.
pub const EXECUTION_STREAM_RECORDS_PER_FRAME: usize = 256;

/// The longest string a streamed record is sized for, in bytes: the gatewayhub's own ceiling on an order
/// client id.
pub const EXECUTION_STREAM_STRING_CEILING_BYTES: usize = 256;

/// The most JSON bytes one record takes on the wire with every string at
/// [`EXECUTION_STREAM_STRING_CEILING_BYTES`]: sixteen strings (a report with an order and its error, a fill with its quote
/// currency and a commission correction), each byte escaped to two (a quote or a backslash) plus its quotes, and 4 KiB for
/// the keys, the numbers and the tags. Re-measured by `proto_tests.rs` against a real record.
pub const EXECUTION_STREAM_WORST_RECORD_JSON_BYTES: usize =
    16 * (2 * EXECUTION_STREAM_STRING_CEILING_BYTES + 2) + 4096;

/// The longest up frame the datahub reads after the open. A writer ends a `Records` frame at
/// [`EXECUTION_STREAM_RECORDS_PER_FRAME`] records or before the record that would cross this, whichever comes
/// first (a string escaped wider than two bytes a byte, or an `Unverified` naming many orders, is what the
/// byte rule is for); a frame over it closes the connection.
pub const EXECUTION_STREAM_FRAME_CEILING_BYTES: u32 = 4 * 1024 * 1024;

/// The default period the publisher sends `Heartbeat` at when it has nothing to send. The datahub states
/// the period it runs in [`Response::ExecutionStreamOpened`]'s `heartbeat_ms`.
pub const EXECUTION_STREAM_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(30);

const _: () = assert!(
    EXECUTION_STREAM_FRAME_CEILING_BYTES <= MAX_FRAME_LEN
        && EXECUTION_STREAM_RECORDS_PER_FRAME * EXECUTION_STREAM_WORST_RECORD_JSON_BYTES + 4096
            <= EXECUTION_STREAM_FRAME_CEILING_BYTES as usize,
    "a full Records frame (every record at its string ceilings) plus its envelope must fit the execution \
     stream's frame ceiling, which must itself fit MAX_FRAME_LEN"
);
const _: () = assert!(
    2 * EXECUTION_STREAM_HEARTBEAT.as_millis()
        <= vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT_MIN.as_millis(),
    "EXECUTION_STREAM_HEARTBEAT must stay at most half the shortest idle read timeout a datahub may be \
     configured with, or an idle stream is reaped between its own heartbeats"
);

/// A client-to-server request.
///
/// The READ verbs carry **typed params** mirroring [`vike_data::HistoryStore`]'s read methods one-for-one.
/// A range rides as decomposed `start` / `end` `Option<i64>` fields (inclusive, epoch-ms) because
/// `vike_data::TimestampRange` derives no serde; the server rebuilds the `TimestampRange`. Results are the
/// `vike-model` value types, which already derive serde.
///
/// Its `JsonSchema` (`ws-schema`, the page's schema of the `/ws` door) names only the verbs a `backtester` may send
/// ([`command_roles`]): every other variant is `schemars(skip)`, and `verbs_tests.rs` holds the two lists equal.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self")]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(rename = "Request"))]
pub enum Request {
    /// Liveness probe — answered by [`Response::Pong`].
    Ping,
    /// Read derived OHLCV bars — mirrors `HistoryStore::load_bars(venue, symbol, interval, range)`.
    /// Answered by [`Response::Bars`] (or [`Response::Error`]).
    LoadBars {
        /// Venue partition (e.g. `"binance"`).
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition (e.g. `"BTCUSDT"`).
        symbol: String,
        /// Bar interval (e.g. `"1d"`).
        #[serde(with = "crate::wire_words::interval::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        interval: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The `source=` lane to read (`HistoryStore::load_bars_sourced_capped`); `None` (or absent) is the
        /// sourceless series, as ever. Never sent to a server without [`FEATURE_BAR_SOURCE`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// `Some` asks for the reply as ONE binary bar-columns body ([`BAR_COLUMNS_MAGIC`],
        /// [`decode_bar_columns_into`]) instead of [`Response::Bars`], plain or LZ4 ([`BarColumnsBody`]); a
        /// refusal is still [`Response::Error`] JSON. `None` (or absent) is the JSON reply, as ever, so a
        /// frame that does not ask is byte-identical to before the field. Never sent to a server without
        /// [`FEATURE_BAR_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
        /// `Some(to)` asks for the bars of `interval` over `[start, end]` folded into bars of the coarser
        /// interval `to` (a whole multiple of `interval`) by `vike_marketdata::resample`, in the datahub: one
        /// bar per epoch-aligned window of `to`, first open, highest high, lowest low, last close, summed
        /// volume. Answered WHOLE, in one reply of at most [`RESAMPLED_BARS_CEILING`] bars: both bounds are
        /// required and `limit` is refused. It rides `columns` like any bar read. `None` (or absent) is the
        /// stored bars, as ever. Never sent to a server without [`FEATURE_BAR_RESAMPLE`], which would ignore
        /// it and answer every stored row of the range.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::wire_words::interval::text_option")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Option<String>"))]
        resample_to: Option<String>,
        /// The MARKET of `venue`'s (a provider's) series to read (`vike_data::HistoryStore::in_market`, the store's
        /// `market=` leaves); `None` (or absent) is the series that names no market, as ever, so a frame that names
        /// none is byte-identical to before the field. Never sent to a server without [`FEATURE_MARKET_READS`],
        /// which would ignore it and answer the market-less series. The same field, under the same rule, on the
        /// three scans below.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        market: Option<Market>,
    },
    /// Read L1 quotes — mirrors `HistoryStore::scan_quotes(venue, symbol, range)`. Answered by
    /// [`Response::Quotes`] (or [`Response::Error`]).
    ScanQuotes {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The `source=` lane to read (`HistoryStore::scan_quotes_sourced_capped`); `None` (or absent) is the
        /// sourceless series, as ever. Never sent to a server without [`FEATURE_SOURCE`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// `Some` asks for the reply as ONE binary columns body ([`QUOTE_COLUMNS`], [`decode_columns_into`])
        /// instead of [`Response::Quotes`], plain or LZ4; a refusal is still [`Response::Error`] JSON. `None`
        /// (or absent) is the JSON reply, so a frame that does not ask is byte-identical to before the field.
        /// Never sent to a server without [`FEATURE_TICK_COLUMNS`]. The same field, under the same rule, on
        /// every tick-level scan below.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
        /// The market to read: [`Self::LoadBars`]' `market`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        market: Option<Market>,
    },
    /// Read executed trades — mirrors `HistoryStore::scan_trades(venue, symbol, range)`. Answered by
    /// [`Response::Trades`] (or [`Response::Error`]).
    ScanTrades {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`TRADE_COLUMNS`]: [`Self::ScanQuotes`]' `columns`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
        /// The market to read: [`Self::LoadBars`]' `market`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        market: Option<Market>,
    },
    /// Read raw L2 book updates — mirrors `HistoryStore::scan_book_updates(venue, symbol, range)`.
    /// Answered by [`Response::BookUpdates`] (or [`Response::Error`]). The first of 0084's family:
    /// see [`FEATURE_SCAN_BOOK_UPDATES`].
    ScanBookUpdates {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`BOOK_UPDATE_COLUMNS`]: [`Self::ScanQuotes`]' `columns`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
        /// The market to read: [`Self::LoadBars`]' `market`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        market: Option<Market>,
    },
    /// Read the CONFLATING depth lane — mirrors `HistoryStore::scan_depth(venue, symbol, range)`.
    /// Answered by [`Response::Depth`] (or [`Response::Error`]).
    ///
    /// ⚠ **Same payload type as [`Self::ScanBookUpdates`], and deliberately its OWN request and
    /// reply variant.** The two read DIFFERENT `kind=` partitions
    /// (`crates/vike-data/src/store/store_kind.rs`), so one shared reply would make a desync
    /// between them undetectable: a conflated lane misread as a lossless one would decode as
    /// plausible data rather than an error.
    ScanDepth {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`DEPTH_COLUMNS`] (never [`BOOK_UPDATE_COLUMNS`], for the reason above):
        /// [`Self::ScanQuotes`]' `columns`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read cohort rows — mirrors `HistoryStore::scan_cohort(venue, asset, range)`. Answered by
    /// [`Response::Cohort`] (or [`Response::Error`]).
    ///
    /// ⚠ The second field is an **ASSET, not a symbol** — the one verb in this family whose middle
    /// argument is not a symbol partition; a field named `symbol` carrying an asset is how a caller
    /// passes the wrong one.
    ScanCohort {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Asset partition — NOT a symbol; see the variant doc.
        asset: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`COHORT_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read perpetual-swap metric rows — mirrors
    /// `HistoryStore::scan_perp_metrics(venue, symbol, range)`. Answered by [`Response::PerpMetrics`]
    /// (or [`Response::Error`]).
    ScanPerpMetrics {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`PERP_METRIC_COLUMNS`]: [`Self::ScanQuotes`]' `columns`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read the text history — mirrors `HistoryStore::scan_texts(text_kind, collector, range)`, the
    /// `kind=text` series. Answered by [`Response::Texts`] (or [`Response::Error`]). Negotiated by
    /// [`FEATURE_SCAN_TEXTS`].
    ///
    /// ⚠ **The range is over the RECEIVED time** (`vike_data::TextRow::received_ms`, the series'
    /// `ts`), never the publication time: a range ending at a decision time is the point-in-time read
    /// (`HistoryStore::texts_as_of`). The two keys are the series' path, and both are open words: a
    /// later text kind (a filing, a central-bank text) is a new `text_kind`, never a new verb.
    ScanTexts {
        /// The text kind (`news`, `economic_calendar`, a later word) — the series' `venue`.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        text_kind: String,
        /// The collector that fetched the rows (`rss`, `forexfactory`) — the series' `symbol`.
        collector: String,
        /// Inclusive start of the RECEIVED-time range (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive end of the RECEIVED-time range (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`TEXT_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read option-chain snapshot rows — mirrors
    /// `HistoryStore::scan_chain(venue, underlying, range)`. Answered by [`Response::Chain`] (or
    /// [`Response::Error`]). Gated by [`FEATURE_SCAN_CHAIN`].
    ///
    /// ⚠ The second field is the UNDERLYING, the series partition of `kind=chain`, never an option's
    /// own instrument name: every option of one underlying is one series. All rows of one snapshot
    /// share a `ts`, so a page holds hundreds of rows per timestamp, and the soft cap cuts only between
    /// two of them.
    ScanChain {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Underlying partition (`BTC`, `BTCUSDT`) — NOT an option's instrument name.
        underlying: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`CHAIN_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read a company's reported XBRL values — mirrors `HistoryStore::scan_financial_facts(venue,
    /// symbol, range)`, the `kind=financial_fact` series. Answered by [`Response::FinancialFacts`] (or
    /// [`Response::Error`]). Negotiated by [`FEATURE_SCAN_SEC_TABLES`].
    ///
    /// ⚠ **The range is over the KNOWABLE time** (`vike_data::FinancialFactRow::filed_ms`, the series'
    /// `ts`), never the period a value describes: a range ending at a decision time is the
    /// point-in-time read (`HistoryStore::financial_facts_as_of`).
    ScanFinancialFacts {
        /// `sec`.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The company's ten-digit CIK.
        symbol: String,
        /// Inclusive start of the KNOWABLE-time range (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive end of the KNOWABLE-time range (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`FINANCIAL_FACT_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read a manager's Form 13F lines — mirrors `HistoryStore::scan_institutional_holdings(venue,
    /// symbol, range)`, the `kind=institutional_holding` series. Answered by
    /// [`Response::InstitutionalHoldings`] (or [`Response::Error`]). Negotiated by
    /// [`FEATURE_SCAN_SEC_TABLES`]. The range is over the KNOWABLE time, as
    /// [`Request::ScanFinancialFacts`]'s is.
    ScanInstitutionalHoldings {
        /// `sec`.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The filing manager's ten-digit CIK.
        symbol: String,
        /// Inclusive start of the KNOWABLE-time range (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive end of the KNOWABLE-time range (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`INSTITUTIONAL_HOLDING_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read the text scores — mirrors `HistoryStore::scan_text_scores(text_kind, model_name, range)`,
    /// the `kind=text_score` series. Answered by [`Response::TextScores`] (or [`Response::Error`]).
    /// Negotiated by [`FEATURE_SCAN_TEXT_SCORES`].
    ///
    /// ⚠ **The range is over the SCORED TEXT's received time** (the series' `ts`), the clock
    /// [`Request::ScanTexts`] reads, so the two point-in-time reads of one decision see the same texts.
    ScanTextScores {
        /// The scored texts' kind (`news`) — the series' `venue`.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        text_kind: String,
        /// The pinned model's name (`finbert`, `all-minilm-l6-v2`) — the series' `symbol`.
        model_name: String,
        /// Inclusive start of the RECEIVED-time range (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive end of the RECEIVED-time range (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`TEXT_SCORE_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read the live strategies' PUBLISHED FORECASTS — mirrors `HistoryStore::scan_forecasts(venue,
    /// symbol, range)`, the `kind=exec_forecast` series the datahub stores from the execution stream.
    /// Answered by [`Response::Forecasts`] (or [`Response::Error`]). Negotiated by
    /// [`FEATURE_SCAN_FORECASTS`].
    ///
    /// The data plane's twin of [`Self::StrategyForecasts`] (the strategy lane's, on the Trade key): the
    /// same store read under the same ceiling, on an Observe key, which is the key a research study's
    /// host holds. The range is over the DECISION time (the series' `ts`), so one ending at a decision
    /// time is the point-in-time read (`HistoryStore::forecasts_as_of`).
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ScanForecasts {
        /// The venue the forecasts were journaled under (the mount's venue).
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The symbol the forecasts named.
        symbol: String,
        /// Inclusive start of the DECISION-time range (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive end of the DECISION-time range (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`FORECAST_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read the stored equity curve — mirrors `HistoryStore::scan_equity(venue, symbol, range)`.
    /// Answered by [`Response::Equity`] (or [`Response::Error`]).
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ScanEquity {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`EQUITY_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Read the Tier-2 exec FILL log — `HistoryStore::scan_execution_fills_head(venue, symbol, range, n)`.
    /// Answered by [`Response::ExecFills`] (or [`Response::Error`]).
    ///
    /// ⚠ **`start`/`end`/`limit` are OPTIONAL and negotiated by [`FEATURE_SCAN_EXECUTION_FILLS_RANGE`]**,
    /// not by the variant: all three are skipped when `None`, so a request without them is
    /// BYTE-IDENTICAL to the frame this variant had before they existed, and an older server
    /// decodes a request WITH them by ignoring them — answering the whole series. That second fact
    /// is why a client sends a window only to a server that advertises the string. With no `limit`
    /// the server answers the whole range or refuses it by name above `SCAN_EXECUTION_FILLS_CEILING`;
    /// with one, a soft whole-`ts` page ([`FEATURE_SCAN_LIMIT`]).
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ScanExecFills {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` (or absent) = unbounded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` (or absent) = unbounded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`EXECUTION_FILL_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
        /// Whether the reply states each fill's booked rate (`vike_data::ExecFillRow::quote_currency`,
        /// `vike_data::ExecFillRow::account_per_quote`, decision 0243 item 6): the columns body's quote-rates section,
        /// written only when a fill of the page is stamped. `false` (skipped, so a request without it is today's
        /// frame): the server answers every fill unstamped, so a reader that cannot read the section is sent none. An
        /// older server ignores the field and answers today's body, whose fills read unstamped.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quote_rates: bool,
    },
    /// Read the Tier-2 ORDER-LIFECYCLE log — `HistoryStore::scan_execution_orders_head(venue, symbol,
    /// range, n)`. Answered by [`Response::ExecOrders`] (or [`Response::Error`]). Negotiated by
    /// [`FEATURE_SCAN_EXECUTION_ORDERS`]: a client refuses locally against a server that does not
    /// advertise it. Same range and soft-`limit` shape as [`Self::ScanEquity`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ScanExecOrders {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// Row cap, `None` (or absent) = every row in the range. SOFT: see [`FEATURE_SCAN_LIMIT`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
        /// The reply as [`EXECUTION_ORDER_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// Point-in-time properties lookup — mirrors `HistoryStore::properties_as_of(venue, symbol, ts)`.
    /// Answered by [`Response::Properties`] (or [`Response::Error`]).
    PropertiesAsOf {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// As-of instant (epoch-ms): the most-recent properties observed at or before this.
        timestamp: i64,
    },
    /// Enumerate every stored series — mirrors `HistoryStore::list_series()`. Answered by
    /// [`Response::SeriesList`] (or [`Response::Error`]).
    ListSeries,
    /// Every stored series with its cheap coverage — mirrors `HistoryStore::inventory()`. Answered by
    /// [`Response::Inventory`] (or [`Response::Error`]).
    Inventory,
    /// The execution-history series of one window — `HistoryStore::execution_series(venue, symbol,
    /// range)`: the `kind=exec_fill` / `kind=exec_order` series of `venue` and `symbol` (`None` = every
    /// one) whose span reaches `[start, end]` (epoch-ms, both inclusive, `None` = unbounded), with every
    /// venue's exec symbols as the filters' choices. Answered by [`Response::ExecutionSeries`] (or
    /// [`Response::Error`]). Negotiated by [`FEATURE_EXECUTION_SERIES`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionSeries {
        /// The venue, `None` = every venue.
        #[serde(default, with = "crate::wire_words::origin::text_option")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Option<String>"))]
        venue: Option<String>,
        /// The symbol, `None` = every symbol.
        symbol: Option<String>,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
    },
    /// One series' coverage plus its commit keys — mirrors `HistoryStore::series_facts(id)`. Answered
    /// by [`Response::SeriesFacts`] (or [`Response::Error`]). Why it exists:
    /// [`FEATURE_SERIES_FACTS`].
    SeriesFacts {
        /// The series whose coverage and commit keys to report.
        #[serde(with = "crate::wire_words::series_id")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "SeriesId"))]
        id: SeriesId,
    },
    /// The UTC days a read of `[start, end]` reads, each with a stamp of its stored parts — mirrors
    /// `HistoryStore::series_days(kind, venue, source, symbol, interval, range)`: a BAR read's (no `kind`, its
    /// `interval` named), or a TICK read's (`kind` `quote`, `trade` or `book`, no interval and no source), stamped over
    /// every part that read takes rows from. Answered by [`Response::SeriesDays`] (or [`Response::Error`], in words,
    /// for a read of no stamped shape). Negotiated by [`FEATURE_SERIES_DAYS`]; a `kind` only to a server advertising
    /// [`FEATURE_SERIES_DAYS_KINDS`], since an older one would skip the unknown field and answer the BAR days.
    SeriesDays {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The `source=` lane, `None` (or absent) = the sourceless series `LoadBars` reads.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// Symbol partition.
        symbol: String,
        /// Bar interval, which a bar read names; absent for a tick read. Every bar frame carries it, so a frame of
        /// before the tick kinds reads as it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::wire_words::interval::text_option")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Option<String>"))]
        interval: Option<String>,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
        /// The read's kind: absent = bars, the verb's only read before the tick kinds (so a bar frame is the bytes it
        /// was), else `quote`, `trade` or `book`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::wire_words::store_kind::option")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Option<StoreKindId>"))]
        kind: Option<StoreKindId>,
    },
    /// The ordinal of the first stored trade of `(venue, symbol)` at or after `at` in the series' one continuous trade
    /// count — mirrors `HistoryStore::trade_ordinal` (decision 0315), what a trade-count bar run (`"60t"`) numbers
    /// its first trade by. Answered by [`Response::TradeOrdinal`], or refused by name when this datahub's maintenance
    /// prunes trades (`crate::refusals::RefusalDatahub::TradeCountPruned`). Negotiated by [`FEATURE_TRADE_ORDINAL`].
    TradeOrdinal {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// The instant (epoch-ms) whose first trade's ordinal is asked.
        at: i64,
    },
    /// The gap ranges in one series' recorded span — `HistoryStore::series_gaps(id)`, judged by the
    /// datahub against the series' trading calendar when its kept row states one (a closed market's
    /// days are no gap: `crates/vike-datahub/src/server/series_gaps.rs`'s `series_gaps_verb`). Answered
    /// by [`Response::SeriesGaps`] (or [`Response::Error`]). `id` rides whole (`SeriesId` is
    /// serde).
    SeriesGaps {
        /// The series whose day-coverage gaps to report.
        #[serde(with = "crate::wire_words::series_id")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "SeriesId"))]
        id: SeriesId,
    },
    /// The CROSS-KIND coverage report — mirrors `HistoryStore::coverage_report()`. Answered by
    /// [`Response::Coverage`] (or [`Response::Error`]).
    ///
    /// No payload: like [`Request::Inventory`] it is a whole-store manifest fold, and the Data
    /// Manager renders all of it at once (a per-instrument verb would be N round trips per screen).
    /// Answers, not slices: day INDICES per kind per instrument, never rows. Negotiated by
    /// [`FEATURE_COVERAGE`].
    Coverage,
    /// Backfill-on-demand (split-plane REQ-9): fetch `(venue, symbol, interval)` history over
    /// `[start, end]` from the venue's public endpoints INTO the server's store, write-through
    /// BEFORE the reply, and answer [`Response::BackfillDone`] — so N clients asking for the same
    /// range cost the venue ONE fetch ("clients request, never fetch").
    ///
    /// **Three lanes, picked from `venue` and `interval`:** the venue's own kline BARS; Dukascopy's
    /// bars, RESAMPLED server-side from ticks it downloads and stores as quotes first (so a
    /// `dukascopy` bar request is a tick download); and the FUNDING-rate series under the reserved
    /// `interval` label below. `BackfillDone` counts bars in every lane (funding points are stored
    /// as bars too).
    ///
    /// SYNCHRONOUS per request over a BOUNDED range: `start`/`end` are REQUIRED (unlike
    /// [`Request::LoadBars`]'s), because an unbounded fetch is unbounded venue I/O. No job id, no
    /// progress stream: the collectors page and pace internally, and the reply IS the completion
    /// event; a range too big for one request is the CLIENT's chunking decision.
    ///
    /// Served ONLY by a `backfill-serve` server with a collector table mounted, negotiated by
    /// [`FEATURE_BACKFILL`]; any other build answers a clean [`Response::Error`] naming what is
    /// missing. ⚠ An `interval` of `vike_marketdata::interval::BarInterval::Funding` (`"funding"`) is a
    /// reserved LABEL, not a step: it selects the funding-rate series, negotiated SEPARATELY by
    /// [`FEATURE_BACKFILL_FUNDING`]. So is `vike_data::source::OPTION_TRADES_INTERVAL`
    /// (`"option-trades"`): the options venue's public trade log of the CURRENCY `symbol` names, with the
    /// hourly chain derived from it, negotiated by [`FEATURE_BACKFILL_OPTION_TRADES`]; its `BackfillDone`
    /// counts trades.
    /// [`FEATURE_BACKFILL_FUNDING`]. So is `vike_data::source::RULES_INTERVAL` (`"rules"`): a
    /// prediction-market venue's archived rules texts into the `kind=text` series whose collector the
    /// `symbol` names, negotiated by [`FEATURE_BACKFILL_MARKET_RULES`]; its `BackfillDone` counts text rows
    /// and states no edges.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    Backfill {
        /// Venue whose PUBLIC history the server fetches from, and the store partition the rows
        /// land in (e.g. `"binance"`). An unsupported venue is an error naming the supported set.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol, in the STORE's spelling — the series key the rows land under. For most venues
        /// that is the venue's own (`"BTCUSDT"` is Binance SPOT), but a Binance PERPETUAL is
        /// spelled with the perpetual marker, `"BTCUSDT.P"`, and the funding lane REFUSES a bare
        /// `"BTCUSDT"`: spot has no funding.
        symbol: String,
        /// Bar interval (e.g. `"1h"`), or the reserved `"funding"` label (see above).
        #[serde(with = "crate::wire_words::interval::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        interval: String,
        /// Inclusive range start (epoch-ms). REQUIRED — see above.
        start: i64,
        /// Inclusive range end (epoch-ms). REQUIRED — see above.
        end: i64,
        /// The MARKET a data vendor's backfill fetches, in the vendor's own word (`venue` is then the vendor:
        /// tardis' exchange id `binance-futures`, databento's dataset `GLBX.MDP3`, a MIC for yahoo), read at the
        /// datahub's door through the vendor's closed table. `None` for a venue's own history, whose market is
        /// the venue. Negotiated by [`FEATURE_BACKFILL_VENDORS`]; skipped while `None`, so every other request
        /// keeps its bytes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        market: Option<String>,
    },
    /// **LIST the [`Request::Backfill`] requests this server is running right now** — on every
    /// connection, not this one. Answered by [`Response::RunningBackfills`] (or
    /// [`Response::Error`]).
    ///
    /// A client that went away stops its own backfill, but a half-open peer and a `fetch` left
    /// running in another session do not; this is how an operator SEES them
    /// (`docs/superpowers/specs/2026-10-01-backfill-cancel-on-client-drop-design.md` §4). An empty
    /// list is the truthful "nothing is running". [`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read): it answers from server state
    /// and changes nothing (0101, verdict 2). Negotiated by [`FEATURE_BACKFILL_CANCEL`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ListBackfills,
    /// **STOP every running [`Request::Backfill`] on one series** at its next chunk boundary.
    /// Answered by [`Response::BackfillsCancelled`] (or [`Response::Error`]) at ONCE: it raises
    /// each request's cancel flag and does NOT wait for any of them to stop.
    ///
    /// A cancelled request stops between two chunks — every earlier chunk stored with its key
    /// spent, nothing partial written — and its OWN connection is answered [`Response::Error`]
    /// naming the cancel, the chunks stored and the rows written, and saying that repeating the
    /// request resumes. Never `BackfillDone`: the window is not in the store. ⚠ A request on a
    /// ONE-BATCH lane is listed and NOT flagged ([`BackfillCancelDone::unstoppable`],
    /// [`BACKFILL_ONE_BATCH`]).
    ///
    /// The series is matched EXACTLY — the three strings the `Backfill` carried — and no request id
    /// is named: the door is "stop this series". [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write) (its arm in
    /// [`required_scope`] says why); negotiated by [`FEATURE_BACKFILL_CANCEL`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CancelBackfill {
        /// The venue, exactly as the running `Backfill` named it.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The symbol, exactly as the running `Backfill` named it.
        symbol: String,
        /// The interval, exactly as the running `Backfill` named it (`"funding"` included).
        #[serde(with = "crate::wire_words::interval::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        interval: String,
    },
    /// **Through which doors each roster venue's history comes, how far back each goes — and what
    /// THIS server can say about its own lanes.** Answered by [`Response::HistoryChannels`] (or
    /// [`Response::Error`]). `docs/superpowers/specs/2026-10-02-history-channels-step2-design.md`
    /// §2.
    ///
    /// The rows are `vike_catalog::history_channels_for`'s as the SERVER's build declares them; the
    /// overlay is the server's alone — whether each lane is mounted, whether the credential it
    /// reads is stored (a presence word, never a value), and what the store holds per kind.
    /// [`crate::history`]'s module doc carries the shape.
    ///
    /// ⚠ **A unit variant: the request names NOTHING**, and adding a parameter is
    /// `docs/decisions/0102-the-history-channels-read-is-an-observe-verb.md`'s reopener (its arm in
    /// [`required_scope`] carries the scope argument). Negotiated by [`FEATURE_HISTORY_CHANNELS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    HistoryChannels,
    /// **Is the gatewayhub up, as this datahub sees it?** Answered by [`Response::GatewayStatus`], a
    /// down gatewayhub included. A unit variant: the request names NOTHING, and a read loop is served
    /// from a cache of a second or two ([`required_scope`]'s arm). Negotiated by
    /// [`FEATURE_GATEWAY_STATUS`](vike_hub_protocol::features::FEATURE_GATEWAY_STATUS).
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    GatewayStatus,
    /// **The venue sessions the gatewayhub recorded**, opened since `since_ms`, newest first; `route` narrows to one
    /// account's route key. Answered by [`Response::GatewayLinks`], from the settings store this datahub already opens: it
    /// dials nothing, so it answers with the gatewayhub down. Negotiated by [`FEATURE_GATEWAY_LINKS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    GatewayLinks {
        /// The start of the window, epoch-ms: a session counts if it was open at any time since.
        since_ms: i64,
        /// One account's route key; `None` is every account and feed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<String>,
        /// One venue: every account of it and its feeds; `None` is every venue.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::wire_words::origin::text_option")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Option<String>"))]
        venue: Option<String>,
    },
    /// **The operator changed the credentials of `account` in the store: tell the running gatewayhub** (decision
    /// 0287), which reconnects that account's sessions on what the store holds now and touches no other. The datahub
    /// RELAYS it (decision 0253: a surface reaches the gatewayhub only through a hub) under its own control key. The
    /// request carries the account's row id and NOTHING else: no value ever crosses, the gatewayhub re-reads the
    /// store. Answered by [`Response::CredentialsChanged`], a gatewayhub that is down included. Negotiated by
    /// [`FEATURE_CREDENTIALS_CHANGED`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CredentialsChanged {
        /// The `account` row id whose credentials changed.
        account: i64,
    },
    /// **IMPORT one archive dataset from the SERVER's own imports directory into the store.**
    /// Answered by [`Response::ArchiveImported`] (or [`Response::Error`]). [`crate::archive`]'s
    /// module doc carries the contract,
    /// `docs/superpowers/specs/2026-09-30-archive-import-lane-design.md` the design.
    ///
    /// ⚠ **The request names NO PATH and NO VENUE**: a format from the server's own registry and
    /// ONE validated directory name ([`crate::archive::validate_import_dataset`]); the server
    /// composes the path and the format decides the venue. A request that could carry a path would
    /// make this wire a remote file reader.
    ///
    /// The PLAN is always computed and returned; `dry_run` decides only whether the import half
    /// runs. Served ONLY by a datahub whose import lane is MOUNTED, negotiated by
    /// [`FEATURE_ARCHIVE_IMPORT`] plus the per-format [`import_format_feature`] entries.
    /// [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write): see [`required_scope`]'s arm. A newtype over
    /// [`crate::archive::ImportSpec`], byte-identical on the wire to a struct variant.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ImportArchive(crate::archive::ImportSpec),
    /// **DOWNLOAD one dataset's daily files of a vendor's bucket into the SERVER's own imports
    /// folder**, where [`Request::ImportArchive`] then reads them. Answered by
    /// [`Response::ArchiveFetched`] (or [`Response::Error`]); [`crate::archive_fetch`]'s module doc
    /// carries the contract. Like the import it names a format and ONE dataset name, never a path or
    /// a bucket; the bucket is the server's `venue_url` row and the AWS key its credential store's.
    /// Served by a datahub whose import lane MOUNTS a download, negotiated by
    /// [`FEATURE_ARCHIVE_FETCH`]. [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write):
    /// it spends the operator's AWS account and writes the server's disk.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    FetchArchive(crate::archive_fetch::FetchSpec),
    /// **A chart is open on a series the store cannot paint — SEED IT.** Answered by
    /// [`Response::SeriesSeeded`] (or [`Response::Error`]).
    ///
    /// ⚠ **A WRITE verb classified [`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read)**:
    /// `docs/decisions/0058-a-chart-gap-fetch-is-an-observe-verb.md` is the argument — read it
    /// before widening anything here; [`required_scope`]'s arm carries the short form. **The
    /// request names a SERIES AND NOTHING ELSE** (no range, bar count, lookback or cadence; the
    /// cost terms both ends need live in [`crate::seed`]), which is the whole difference from
    /// [`Request::Backfill`]'s client-named range. **Adding a parameter here is the first bullet of
    /// 0058's reopen list, not a small change.**
    ///
    /// It SEEDS; it does not MAINTAIN: one window per series per process (a repeat is free,
    /// `SeedDone::repeated`); deepening or refreshing a series is [`Request::Backfill`]'s job.
    /// Negotiated by [`FEATURE_SEED_SERIES`]; an unarmed server answers
    /// `SeriesSeeded { armed: false, .. }` rather than an error.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    SeedSeries {
        /// Venue whose PUBLIC kline REST the server fetches from, in the server's own table
        /// spelling (e.g. `"binance"`). A venue with no collector is an error naming the
        /// supported set — the identical refusal [`Request::Backfill`] gives.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol, in the venue's own spelling (e.g. `"BTCUSDT"`, `"BTC-USDT-SWAP"`). Bounded in
        /// length AND charset by `vike_hub_protocol::wire_ident::validate_seed_symbol` before it reaches a bridge,
        /// because the binance kline URL interpolates it unencoded.
        symbol: String,
        /// Bar interval (e.g. `"5m"`). Checked against [`crate::seed::SEED_INTERVALS`] at the
        /// server's door, before dispatch — see that constant, and the ⚠ in [`crate::seed`]'s
        /// module doc for the hole it stands in front of.
        #[serde(with = "crate::wire_words::interval::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        interval: String,
        /// **What KIND of instrument `symbol` names**, when the caller knows —
        /// `docs/decisions/0061` Phase 3, negotiated by [`FEATURE_SEED_CLASS`].
        ///
        /// ⚠ `default` + `skip_serializing_if` are load-bearing: a `None` frame is BYTE-IDENTICAL
        /// to the one shipped before this field existed, so a chart that names no class costs an
        /// older daemon nothing.
        ///
        /// ⚠ **It NARROWS the route; it moves no term of the cost** (the window, bar count, venue
        /// and interval sets, rate and per-process series cap stay server constants), so it is not
        /// the parameter 0058's first reopen bullet forbids: it can only make the server refuse a
        /// series it would otherwise have fetched from the wrong book.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        class: Option<vike_model::AssetClass>,
    },
    /// **LIST ONE VENUE'S INSTRUMENTS** — the verb behind the Data Manager's catalog refresh.
    /// Answered by [`Response::VenueCatalog`] (or [`Response::Error`]).
    ///
    /// ⚠ **[`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) and NOT A WRITE**
    /// (`docs/decisions/0062-a-venue-catalog-fetch-is-an-observe-verb-and-not-a-write.md`; its arm
    /// in [`required_scope`] carries the argument). Nothing enters the served store; the durable
    /// copy of a catalog is the CLIENT's own `vike_catalog::persist` cache, and the server keeps
    /// only an in-process TTL memo. **Persisting anything here makes this a write and re-imposes
    /// 0058's four-part rule; adding a parameter is the first bullet of 0062's reopen list.** The
    /// request names a VENUE and nothing else; the cost terms both ends need live in
    /// [`crate::catalog`]. A CREDENTIALED venue (alpaca) is refused BY CONSTRUCTION
    /// with [`crate::catalog::CatalogRefusal::NeedsCredentials`].
    ///
    /// Negotiated by [`FEATURE_VENUE_CATALOG`]; an unarmed server answers
    /// [`crate::catalog::CatalogOutcome::NotArmed`] rather than an error.
    VenueCatalog {
        /// The venue, in the canonical roster spelling (e.g. `"binance"`), bounded in length AND
        /// charset by `vike_hub_protocol::wire_ident::validate_catalog_venue` at the server's door. A venue with
        /// no provider in this build is a [`crate::catalog::CatalogRefusal::NotServed`] carried in
        /// the SUCCESS variant — unlike every other unknown-venue path on this wire, because "which
        /// venues can I refresh" is a routine question and an error is the wrong shape for it.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
    },
    /// **ONE UNDERLYING'S OPTION-CHAIN SNAPSHOT** — the verb behind the desktop's Options tool.
    /// Answered by [`Response::OptionsChain`] (or [`Response::Error`]).
    ///
    /// ⚠ **[`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) and NOT A WRITE**, [`Request::VenueCatalog`]'s class: nothing enters
    /// the served store on this request's account, and the request names a venue, an underlying and
    /// at most [`crate::options::MAX_OPTIONS_EXPIRIES`] dates — every one SELECTING from what the
    /// server already holds. Which chains are polled, which instruments are streamed and how often
    /// are the server's; no client input reaches the venue. **Adding a parameter that reaches the
    /// venue (a strike window, a stream focus, a cadence) changes that classification.**
    ///
    /// Negotiated by [`FEATURE_OPTIONS_CHAIN`]; a server built without the lane answers
    /// [`crate::options::OptionsChainOutcome::NotArmed`] rather than an error.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    OptionsChain {
        /// The venue, in the canonical roster spelling (`"deribit"`). A venue the server's lane
        /// does not serve is a [`crate::options::OptionsRefusal::UnknownVenue`] in the SUCCESS
        /// variant, the [`Request::VenueCatalog`] rule.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The underlying, in the venue's own currency code (`"BTC"`, `"ETH"`, `"SOL"`).
        underlying: String,
        /// The expiries wanted, ISO `YYYY-MM-DD`. EMPTY means the front expiry only; one the server
        /// does not list is OMITTED from the answer; more than
        /// [`crate::options::MAX_OPTIONS_EXPIRIES`] is refused. All three bounded by
        /// [`crate::options::validate_options_request`] at the server's door.
        #[serde(with = "crate::wire_words::day::text_vec")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<String>"))]
        expiries: Vec<String>,
    },
    /// **READ THE VENUE'S OPTION LISTING AGAIN, NOW** — the "refresh the option list" a user asks for
    /// when an underlying was listed or delisted (the lane reads it on its own at most hourly).
    /// Answered by [`Response::OptionsRefreshed`], or [`Response::Error`] with the reason the listing
    /// could not be had (a gatewayhub that is down, a venue read that failed, a build without the lane).
    ///
    /// ⚠ **[`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read)**: it writes nothing, names only a
    /// venue, and the venue cost is the gatewayhub's to bound: inside a minute of its last read of the
    /// listing it answers the listing it holds, so no client can make the box ask faster than that.
    ///
    /// Negotiated by [`FEATURE_OPTIONS_REFRESH`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    OptionsRefresh {
        /// The venue, in the canonical roster spelling (`"deribit"`). A venue the lane does not serve
        /// is a [`Response::Error`] naming the ones it does.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
    },
    /// **THE NEWS FEED SNAPSHOT** — the verb behind the desktop's News window. Answered by
    /// [`Response::NewsFeed`] (or [`Response::Error`]).
    ///
    /// ⚠ **[`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) and NOT A WRITE**, [`Request::OptionsChain`]'s class: it answers from
    /// the server's in-memory cache. The request names NO feed, URL or cadence — which providers are
    /// polled, how often and with what are the server's — so no client input reaches a provider.
    /// **Adding a parameter that reaches a provider changes that classification.**
    ///
    /// Negotiated by [`FEATURE_TOOL_FEEDS`]; a server built without the lane answers
    /// [`crate::tool_feeds::DatahubPollOutcome::NotArmed`] rather than an error.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    NewsFeed {
        /// The generation the caller already holds. Equal to the server's current generation, the
        /// answer is [`crate::tool_feeds::DatahubPollOutcome::Unchanged`] and carries no rows.
        if_generation: Option<u64>,
    },
    /// **THE ECONOMIC-CALENDAR SNAPSHOT** (the ForexFactory week the server holds) — the verb
    /// behind the desktop's Calendar window. [`Request::NewsFeed`]'s class and argument, verbatim.
    /// Answered by [`Response::EconomicCalendar`] (or [`Response::Error`]); negotiated by
    /// [`FEATURE_TOOL_FEEDS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    EconomicCalendar {
        /// As on [`Request::NewsFeed`].
        if_generation: Option<u64>,
    },
    /// **ONE WEEK'S EARNINGS, DIVIDENDS AND IPOs** — the verb behind the desktop's three equity
    /// windows. [`Request::NewsFeed`]'s class and argument, and the one parameter is a SELECTION
    /// from what the server serves: a Monday within [`crate::tool_feeds::EQUITY_WEEKS_AHEAD`] weeks
    /// of the server's current week ([`crate::tool_feeds::validate_equity_week`]); anything else is
    /// a typed [`crate::tool_feeds::DatahubPollRefusal::WeekOutOfRange`] in the SUCCESS variant.
    /// Answered by [`Response::EquityCalendar`] (or [`Response::Error`]); negotiated by
    /// [`FEATURE_TOOL_FEEDS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    EquityCalendar {
        /// The Monday of the week wanted, ISO `YYYY-MM-DD`. A malformed value is refused by
        /// [`crate::tool_feeds::validate_equity_week_shape`] at the server's door.
        #[serde(with = "crate::wire_words::day::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        week_start: String,
        /// As on [`Request::NewsFeed`], for THIS week's cache.
        if_generation: Option<u64>,
    },
    /// **DELETE stored series, IRREVERSIBLY** — the one verb on this wire that destroys data.
    /// Answered by [`Response::Deleted`] (or [`Response::Error`]).
    ///
    /// It always computes and returns the PLAN — which series matched, what they hold, and who
    /// wrote them — and `dry_run` decides only whether the second half happens. No preview token on
    /// the wire: a caller runs `dry_run: true` first, and the surfaces that need a bound
    /// confirmation (the CLI's typed line, the MCP tool's `preview_token`) build it on their side.
    ///
    /// ⚠ Served ONLY by a KEYED server, refused OUTRIGHT by a key-less one whatever the request
    /// says ([`FEATURE_DELETE_SERIES`] carries the argument); a keyed server also requires
    /// `Scope::Write`.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    DeleteSeries {
        /// Which series to remove — the four identity dimensions, with an OMITTED one as the only
        /// wildcard. The server intersects it with its own enumeration; nothing here builds a path.
        #[serde(with = "crate::wire_words::series_selector")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "SeriesSelector"))]
        selector: SeriesSelector,
        /// The commit-key prefix EVERY key of EVERY matched series must carry. `None` skips the
        /// assertion, which the server permits only for a fully-named single series — a SWEEP with
        /// no assertion is refused, because that is where "by name" stops being a name.
        produced_by: Option<String>,
        /// `true` computes and returns the plan and deletes nothing.
        dry_run: bool,
    },
    /// **Open a MARKET-DATA push stream on this connection** — the wire's one MODE SWITCH.
    ///
    /// Sent on a fresh connection and answered positionally with exactly one
    /// [`Response::MarketDataSubscribed`], **the last positional frame that socket will carry**: after it
    /// the server never reads this direction again and writes only [`Response::MarketData`].
    /// [`crate::market`]'s module doc states the invariant and its one exception — a
    /// [`Response::Error`] answer has NOT switched the connection, and a client that gets one must
    /// keep using the socket positionally rather than starting a reader thread.
    ///
    /// ⚠ **`refused` is PER-SPEC; a whole-request failure is [`Response::Error`].** A build with no
    /// hub does not answer `MarketDataSubscribed { accepted: [], refused: [all] }` — that would mode-switch
    /// the connection into a heartbeat-only writer that never sends a frame (hence no
    /// `HubNotMounted` in [`crate::market::MarketDataRefusal`]).
    ///
    /// ⚠ **There is deliberately NO long-lived control connection.** A session's mutation channel
    /// is [`Request::MarketDataUpdate`] on an ordinary short-lived connection, so a dead control connection
    /// is not a STATE: a client that cannot reach a persistent control socket cannot unsubscribe
    /// and leaks topics until its stream drops.
    ///
    /// [`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) — see [`required_scope`] and
    /// `docs/decisions/0052-a-market-data-subscription-is-an-observe-verb.md`.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    MarketDataSubscribe {
        /// The subscriptions wanted. Each is accepted (possibly with a CLAMPED `depth_levels`) or
        /// refused with its own reason; `accepted` echoes the server's AUTHORITATIVE spec.
        specs: Vec<crate::market::MarketDataSpec>,
    },
    /// **Change an existing market-data session's subscription set**, answered positionally with
    /// [`Response::MarketDataUpdated`].
    ///
    /// ⚠ **Sent on an ORDINARY, SHORT-LIVED connection — never on the stream socket**, whose server
    /// side has left its read loop: a frame written there is never read and the caller waits
    /// forever. The `crates/vike-datahub-client/src/remote.rs` dial-per-request shape.
    ///
    /// ⚠ `remove` matches on the KEY `(venue, symbol, lane)` and IGNORES `depth_levels` — depth is
    /// not part of a subscription's identity (`crate::market::MarketDataSpec::key`). An unknown or expired
    /// `session` is [`Response::Error`], not a refusal list.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    MarketDataUpdate {
        /// The session minted by the [`Response::MarketDataSubscribed`] that opened the stream.
        session: crate::market::MarketDataSessionId,
        /// Specs to ADD. Refusals are per-spec.
        add: Vec<crate::market::MarketDataSpec>,
        /// Specs to REMOVE, matched on their key.
        remove: Vec<crate::market::MarketDataSpec>,
    },
    /// **Open a STRATEGY-LANE stream on this connection** - the wire's second MODE SWITCH, for the
    /// tradehub's price path (wave 2 of `vike-gatewayhub`; `docs/decisions/0164-one-daemon-owns-every-venue-connection-vike-gatewayhub.md`
    /// verdict 2 and `docs/decisions/0167-one-live-data-tube-vike-market-stream-on-a-data-plane-tier.md`).
    ///
    /// Sent on a fresh connection authenticated under [`Scope::Trade`] and answered positionally with
    /// exactly one [`Response::StrategyOpened`], **the last positional frame that socket will carry**:
    /// after it the socket speaks the TUBE's frames and nothing else - the client sends
    /// `vike_market_stream::wire::StreamUp` (its subscriptions are in-band `Sub` / `Unsubscribe`, so there is
    /// no `StratUpdate` verb and no spec list here) and the daemon sends `StreamDown`. A
    /// [`Response::Error`] answer has NOT switched the connection: it stays positional, exactly as
    /// [`Request::MarketDataSubscribe`]'s refusals do.
    ///
    /// ONE venue per stream, because the tube's receiving engine is one venue's client: the strategy
    /// lane's client holds a stream per distinct venue (and network).
    ///
    /// [`VerbScope::Trade`](vike_hub_protocol::auth::VerbScope::Trade), and no other scope is admitted to it (and `Trade` is admitted to nothing
    /// but the lane's verbs and [`Request::ExecutionStreamOpen`]): see [`required_scope`] and
    /// [`scope_admits`](vike_hub_protocol::auth::scope_admits). Negotiated by [`FEATURE_STRATEGY_LANE`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    StrategyOpen {
        /// The venue's roster slug.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The network the venue's feed runs on, for the one venue whose feed follows the account tier
        /// (Hyperliquid): a [`vike_model::VenueNetwork`] word, read EXACTLY. `None` is the main
        /// network, and is the only value any other venue takes - the daemon refuses a network on a
        /// venue that has none, rather than ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        network: Option<String>,
    },
    /// **Read one perpetual's STORED FUNDING SETTLEMENTS on the strategy lane's key**: the settlements of
    /// `(venue, symbol)` in `[start, end]` (epoch-ms, both inclusive) out of the store's `kind=perp_metrics`
    /// series (its rows carrying a rate, decision 0328; written by the funding backfill and by the datahub's
    /// own recording of the live funding lane), answered positionally with [`Response::PerpMetrics`]: one row a
    /// settlement, its `funding_rate` and the `mark` the venue valued it at (`None` for none). A restarted
    /// PAPER engine catches up the settlements it missed from it (decision 0262's amendment of 2026-11-08).
    ///
    /// Sent on a positional connection authenticated under [`Scope::Trade`], never after a
    /// [`Request::StrategyOpen`] on the same socket. [`VerbScope::Trade`](vike_hub_protocol::auth::VerbScope::Trade)
    /// like the open (the tradehub holds no Observe key); a READ of the store under the server's bar ceiling
    /// that calls no venue. Negotiated by [`FEATURE_FUNDING_HISTORY`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    StrategyFundingHistory {
        /// The venue's roster slug.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The series symbol (the strategy lane's spelling, the store's key).
        symbol: String,
        /// The first settlement time to answer, epoch-ms (inclusive).
        start: i64,
        /// The last settlement time to answer, epoch-ms (inclusive).
        end: i64,
    },
    /// **Read one STORED BAR SERIES an input of a live strategy mount reads** (decision 0271's live half): the
    /// bars of `(venue, symbol, interval)` in `[start, end]` (epoch-ms, both inclusive), the venue's own candles
    /// or one `source=` lane of them (a user's `user-<label>` CSV import), answered positionally with
    /// [`Response::Bars`]: `LoadBars`' read, on the strategy lane's key.
    ///
    /// Sent on a positional connection authenticated under [`Scope::Trade`], never after a
    /// [`Request::StrategyOpen`] on the same socket. [`VerbScope::Trade`](vike_hub_protocol::auth::VerbScope::Trade)
    /// like the open; a READ of the store under the server's bar ceiling that calls no venue. Negotiated by
    /// [`FEATURE_INPUT_BARS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    StrategyInputBars {
        /// The venue's roster slug.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The series symbol (the store's key).
        symbol: String,
        /// Bar interval (e.g. `"1d"`).
        #[serde(with = "crate::wire_words::interval::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        interval: String,
        /// The `source=` lane, `None` for the venue's own candles.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// The first bar time to answer, epoch-ms (inclusive).
        start: i64,
        /// The last bar time to answer, epoch-ms (inclusive).
        end: i64,
        /// `Some` asks for the reply as ONE bar-columns body ([`BAR_COLUMNS_MAGIC`]), plain or LZ4, as
        /// [`Request::LoadBars`]' `columns` does; `None` (an older client) is answered [`Response::Bars`]. Never sent to
        /// a server without [`FEATURE_INPUT_BAR_COLUMNS`], which would ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// **Read one symbol's FACTS for a paper account that holds no trade lease** (decision 0285's amendment of
    /// 2026-11-16: a polymarket paper account's token, like every venue's symbol, fills at the current quote): the
    /// facts the store holds for `(venue, symbol)` now (`properties_as_of`, the rows PM-2's recorder writes), else
    /// the venue's public catalog row of exactly `symbol`, read ONCE through the gatewayhub's keyless search on the
    /// datahub's own Read key, answered positionally with [`Response::Properties`]; neither is a
    /// [`Response::Error`] in words. Nothing is written.
    ///
    /// Sent on a positional connection authenticated under [`Scope::Trade`], never after a
    /// [`Request::StrategyOpen`] on the same socket. [`VerbScope::Trade`](vike_hub_protocol::auth::VerbScope::Trade)
    /// like the open; its venue call is the Read scope's catalog search (bounded by the venue's own universe and
    /// the gatewayhub's resolve bound), made by the datahub on the tradehub's behalf. Negotiated by
    /// [`FEATURE_SYMBOL_FACTS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    StrategySymbolFacts {
        /// The venue's roster slug.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The symbol (a polymarket token id).
        symbol: String,
    },
    /// **Read the STORED FORECASTS the live strategies published for `(venue, symbol)`** (book W9, the live
    /// drift rule): the `kind=exec_forecast` rows whose decision time `ts` lies in `[start, end]` (epoch-ms,
    /// both inclusive), every mount's, ts-ascending, answered positionally with [`Response::Forecasts`]. A range
    /// that ends at a decision time is the POINT-IN-TIME read: nothing decided after it.
    ///
    /// ⚠ **Every mount's, by choice, not by omission.** The Trade key names a NODE, never a mount, so this server
    /// cannot tell which mounts the caller runs; the rows carry their `mount_id` and the reader keeps its own (the
    /// tradehub's model drift rule filters by its `mount_id`). Nothing is widened by it: the same rows of every
    /// mount are on [`Self::ScanForecasts`] under the Observe key, as every account's fills are on `ScanExecFills`.
    /// On a datahub that two nodes share, either node reads the other's forecasts.
    ///
    /// Sent on a positional connection authenticated under [`Scope::Trade`], never after a
    /// [`Request::StrategyOpen`] on the same socket. [`VerbScope::Trade`](vike_hub_protocol::auth::VerbScope::Trade)
    /// like the open (the tradehub holds no Observe key); a READ of the store under the server's forecast
    /// ceiling that calls no venue. Negotiated by [`FEATURE_FORECASTS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    StrategyForecasts {
        /// The venue's roster slug (the mount's venue the forecasts were journaled under).
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The symbol the forecasts named (the store's key).
        symbol: String,
        /// The first decision time to answer, epoch-ms (inclusive).
        start: i64,
        /// The last decision time to answer, epoch-ms (inclusive).
        end: i64,
        /// The reply as [`FORECAST_COLUMNS`]: [`Self::ScanQuotes`]' `columns`, never sent to a server without
        /// [`FEATURE_SCAN_COLUMNS`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<BarColumnsBody>,
    },
    /// **Read one perpetual's STORED PERP METRICS on the strategy lane's key** (decision 0328, verdict 4: a live
    /// strategy mount's declared perp-metrics input): the rows of `(venue, symbol)`'s `kind=perp_metrics` series
    /// whose `ts` lies in `[start, end]` (epoch-ms, both inclusive), every producer's row (funding rate, mark,
    /// premium, open interest), ts-ascending as the store returns them, answered positionally with
    /// [`Response::PerpMetrics`]. The caller merges one `ts`'s rows (`vike_data::perp_metrics_log::merged_by_ts`).
    ///
    /// Sent on a positional connection authenticated under [`Scope::Trade`], never after a
    /// [`Request::StrategyOpen`] on the same socket. [`VerbScope::Trade`](vike_hub_protocol::auth::VerbScope::Trade)
    /// like the open (the tradehub holds no Observe key); a READ of the store under the server's perp-metrics
    /// ceiling that calls no venue. Negotiated by [`FEATURE_PERP_METRICS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    StrategyPerpMetrics {
        /// The venue's roster slug.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The series symbol (the store's key).
        symbol: String,
        /// The first row time to answer, epoch-ms (inclusive).
        start: i64,
        /// The last row time to answer, epoch-ms (inclusive).
        end: i64,
    },
    /// **Open an UPLOAD of a user's CSV into a `user-*` lane** (decision 0272): the series and the
    /// file's size. Answered [`Response::CsvUploadReady`] or refused, before a byte of the file is
    /// sent; then [`Request::CsvUploadChunk`]s and one [`Request::CsvUploadEnd`] on the SAME connection.
    /// [`crate::upload`]'s module doc carries the exchange. A
    /// [`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) write: see [`required_scope`]'s arm.
    /// Negotiated by [`FEATURE_CSV_UPLOAD`], which only an ARMED server advertises.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CsvUpload(crate::upload::CsvUploadSpec),
    /// The next piece of an open upload's text, at most [`crate::upload::UPLOAD_CHUNK_BYTES`]; answered
    /// [`Response::CsvUploadReceived`]. Outside an upload it is refused.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CsvUploadChunk {
        /// The text, in the file's order.
        text: String,
    },
    /// Every declared byte is sent: decode the file and, unless the upload is a dry run, store it.
    /// Answered [`Response::CsvUploaded`]. Its reply wait is the client's, as an import's is.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CsvUploadEnd,
    /// **The named symbol lists the asking person sees** (the desktop's DataSets): the server's shared
    /// lists and that person's own, as the server's settings database holds them
    /// (`vike_secrets::symbol_set`). Answered [`Response::SymbolSets`]; an EMPTY list is the ordinary
    /// first state, and the client shows its built-in defaults over it. Negotiated by
    /// [`FEATURE_SYMBOL_SETS`].
    SymbolSets,
    /// **Save one of the asking person's lists**, replacing their list of the same name. A
    /// [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write) verb. Answered
    /// [`Response::SymbolSets`] with every list after the write, or a refusal (a name another person
    /// holds while the server keeps its `vike.db` in step included). Names are per person: a save never
    /// touches a shared list or another person's.
    SetSymbolSet {
        /// The list.
        #[serde(with = "crate::wire_words::symbol_set")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "vike_data::datasets::SymbolSet"))]
        set: vike_data::datasets::SymbolSet,
    },
    /// **Remove the asking person's list called `name`.** A
    /// [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write) verb, answered as
    /// [`Request::SetSymbolSet`]; a name no list of theirs has removes nothing, and a shared list's is
    /// refused.
    DeleteSymbolSet {
        /// The list's name.
        name: String,
    },
    /// **Every venue's FETCHED instrument list the datahub keeps** (`<project>/instruments/<venue>.json`) and the
    /// operator's own credentialed lists: the desktop's startup read of the symbol universe. Answered
    /// [`Response::InstrumentLists`]. Negotiated by [`FEATURE_INSTRUMENT_LISTS`].
    InstrumentLists,
    /// **The kept instrument lists of `venues` alone**: [`Request::InstrumentLists`]' answer with only those venues'
    /// fetched lists, operator's lists and share splits, each as the whole answer carries it
    /// (`crate::catalog::InstrumentListsReply::of_venues`, the one filter). Answered [`Response::InstrumentLists`].
    /// Negotiated by [`FEATURE_INSTRUMENT_LISTS_OF_VENUES`].
    InstrumentListsOfVenues {
        /// The roster venues (`binance`); a venue the datahub keeps no list of answers none.
        #[serde(with = "crate::wire_words::origin::text_vec")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<String>"))]
        venues: Vec<String>,
    },
    /// **The kept rows and share splits of `venues` in BINARY, each venue with its version STAMP** (the owner's "yes
    /// both" of 2026-11-19): for each venue the rows and splits [`Request::InstrumentListsOfVenues`] carries (its kept
    /// list's instruments and its share splits, not the operator's own lists) as msgpack, in ONE binary body
    /// ([`KEPT_ROWS_MAGIC`], [`decode_kept_rows`]) or a [`Response::Error`]. A venue whose stamp `known` holds is
    /// answered "unchanged", its stamp alone. Negotiated by [`FEATURE_KEPT_ROWS_STAMPED`].
    KeptRowsOfVenues {
        /// The roster venues (`binance`), each answered once; a venue the datahub keeps no list of has no rows.
        #[serde(with = "crate::wire_words::origin::text_vec")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<String>"))]
        venues: Vec<String>,
        /// The stamp the reader holds of each venue, from an earlier answer; a venue absent here is sent whole.
        #[serde(with = "crate::wire_words::kept_stamps")]
        #[cfg_attr(
            feature = "ws-schema",
            schemars(with = "std::collections::BTreeMap<String, String>")
        )]
        known: std::collections::BTreeMap<String, String>,
        /// **The names the reader looks each venue's rows up by** (the owner's yes of 2026-12-29), a venue's own
        /// spelling of an instrument or its user or store name: a venue here is answered only the rows those lookups
        /// read (`vike_catalog::kept_rows_of_names`), every other one whole. An older datahub, which knows no such key,
        /// answers each venue whole, which answers every such lookup the same. At most [`KEPT_NAMES_ASKED_MAX`] names.
        #[serde(
            default,
            skip_serializing_if = "std::collections::BTreeMap::is_empty",
            with = "crate::wire_words::origin_keys"
        )]
        #[cfg_attr(
            feature = "ws-schema",
            schemars(with = "std::collections::BTreeMap<String, Vec<String>>")
        )]
        names: std::collections::BTreeMap<String, Vec<String>>,
    },
    /// **Refresh one venue's list now, or every venue's** (`None`): fetched through the catalog lane and the
    /// gatewayhub as [`Request::VenueCatalog`] is, then KEPT by the datahub — which is what makes it a
    /// [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write) verb (`docs/decisions/0062`'s amendment of
    /// 2026-11-12). Answered [`Response::InstrumentListsRefreshed`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    RefreshInstrumentLists {
        /// The venue, or `None` for every venue the lane serves.
        #[serde(default, with = "crate::wire_words::origin::text_option")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Option<String>"))]
        venue: Option<String>,
    },
    /// **The instruments the operator adds BY HAND** (`vike_secrets::operator_instrument`), one at a time: each symbol
    /// of `add` is looked up on `venue` through the gatewayhub (the venue's own lookup over a session it already
    /// holds) or, with `stated`, takes the operator's stated facts; each of `remove` is removed. The datahub folds the
    /// rows into the venue's kept list (`<project>/instruments/<venue>.json`), so every reader of the kept lists reads
    /// them too, and a refresh never erases them. Empty `add` and `remove` change nothing: that is how a client reads
    /// every row. A [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write) verb (the operator's own rows, and
    /// a lookup spends the operator's venue session). Answered [`Response::OperatorInstruments`]. Negotiated by
    /// [`FEATURE_OPERATOR_INSTRUMENTS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    OperatorInstruments {
        /// The roster venue `add` and `remove` name; unread when both are empty.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The symbols to add, as the operator typed them (`EURUSD`).
        add: Vec<String>,
        /// The symbols to remove: the venue's own name of a row, or the word it was added under.
        remove: Vec<String>,
        /// The facts of every symbol of `add`, stated by the operator for a venue that cannot answer them; `None` asks
        /// the venue.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stated: Option<crate::catalog::StatedInstrumentFacts>,
    },
    /// **The open split warnings** (the owner's ruling of 2026-11-17): every stored share series' overnight jump that
    /// looks like a split no `stock_split` row covers, found as the datahub stored it, minus those a row covers now.
    /// A read of the datahub's memory and one table of its settings store; it writes nothing and calls no vendor.
    /// Answered [`Response::SplitWarnings`]. Negotiated by [`FEATURE_SPLIT_WARNINGS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    SplitWarnings,
    /// **The live tokens of the rolling families this datahub's recorder records** (a Polymarket up/down family's
    /// live windows, `crate::family`): what the recorder holds of them, answered from memory. The request names
    /// nothing and no venue is asked on it, so the server bounds its whole cost (decision 0052's rule). Answered
    /// [`Response::LiveFamilyTokens`]; a datahub that runs no recorder answers [`Response::Error`] in words.
    /// Negotiated by [`FEATURE_LIVE_FAMILY_TOKENS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    LiveFamilyTokens,
    /// **Open the EXECUTION STREAM of one journal on this connection** (the FIX drop copy): the tradehub sends
    /// every execution and order-lifecycle record its OMS journaled, the datahub stores them and acknowledges.
    ///
    /// Answered positionally with exactly one [`Response::ExecutionStreamOpened`], **the last positional frame
    /// that socket will carry**: after it the tradehub sends `crate::execution_stream::ExecutionStreamUp` and the
    /// datahub `ExecutionStreamDown`, and nothing else (that module's doc is the grammar). A
    /// [`Response::Error`] answer (no writable store, a malformed id) has NOT switched the connection. A second
    /// open of the same `journal_id` wins, and the datahub closes the older socket.
    ///
    /// [`VerbScope::Trade`](vike_hub_protocol::auth::VerbScope::Trade): the tradehub's datahub trade key, so neither
    /// a Read nor a Write key can inject an execution. Negotiated by [`FEATURE_EXECUTION_STREAM`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionStreamOpen {
        /// The journal DIRECTORY's identity, `crate::execution_stream::validate_journal_id`'s shape.
        journal_id: String,
        /// The daemon's identity line (its profile, `NO DAEMON PROFILE` when empty), for the operator.
        tradehub: String,
        /// The oldest record the journal still holds.
        oldest_sequence: u64,
        /// The newest DURABLE record.
        head_sequence: u64,
    },
    /// **Every journal's execution stream this datahub keeps**: the cursor, whether a tradehub is streaming
    /// it, and the windows it knows it lacks. Answered [`Response::ExecutionStreams`]. A
    /// [`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) read of the datahub's settings store; it
    /// names nothing. Negotiated by [`FEATURE_EXECUTION_STREAM`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionStreams,
    /// **Every account's latest position snapshot at or before `at_or_before_ms`**, one per account: what an account's
    /// window opens from (`vike_secrets::execution_streams::read_account_positions`). Answered
    /// [`Response::ExecutionAccountPositions`]; an account with none that early is absent. A
    /// [`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) read of the datahub's settings store. Negotiated
    /// by [`FEATURE_EXECUTION_STREAM`], which no build without it advertised.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionAccountPositions {
        /// The window's start, epoch milliseconds.
        at_or_before_ms: i64,
    },
    /// **Import a venue account's TRADE-HISTORY EXPORT into `kind=exec_fill`** (`vike-trader data history import
    /// binance-my-trades --file myTrades.json --symbol BTCUSDT`; the `exec_trade_backfill` bin it replaced is deleted,
    /// 2026-11-28: only the datahub writes the store): the client sends the export's text, at most
    /// [`crate::upload::UPLOAD_CHUNK_BYTES`] of it in this one frame, and the datahub parses it and appends its fills
    /// ONCE under the fill window's commit key, so the same export again writes nothing. A
    /// [`VerbScope::Write`](vike_hub_protocol::auth::VerbScope::Write) verb (an account's own fills). Answered
    /// [`Response::BackfillDone`], the fill window as its two edges. Negotiated by [`FEATURE_IMPORT_EXEC_FILLS`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ImportExecFills {
        /// The venue whose export it is (`binance`, the one whose `myTrades` JSON the datahub reads).
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// The symbol the fills are kept under.
        symbol: String,
        /// The export's text, as the venue wrote it.
        export: String,
    },
    /// **The datahub's own status block** (`vike_hub_protocol::status::DaemonStatus`: its build, uptime, readiness,
    /// ERROR and WARN line totals and its own numbers; nothing about trading). Answered [`Response::Status`]. A
    /// [`VerbScope::Read`](vike_hub_protocol::auth::VerbScope::Read) read of the process's memory. Served on BOTH
    /// planes (the backtesthub answers its own), so it is on neither `vike_hub_protocol::plane` roster, like `Ping`.
    /// Negotiated by `vike_hub_protocol::features::FEATURE_DAEMON_STATUS`.
    Status,
    /// [`Request::Inventory`]'s rows of one of `kinds` kept under one of `venues` — mirrors
    /// `HistoryStore::inventory_of(kinds, venues)`: each stored series with its cheap coverage, walked and folded over
    /// those `kind=…/venue=…` subtrees alone. An empty list answers nothing. Answered by [`Response::Inventory`] (or a
    /// refusal), in the store's series order; a `backtester` is answered its market series its rule lists, as for
    /// `Inventory`. Negotiated by [`FEATURE_INVENTORY_OF`].
    InventoryOf {
        /// The store kinds, by word in JSON (`bar`, `perp_metrics`, `properties`, …).
        #[serde(with = "crate::wire_words::store_kind::vec")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<StoreKindId>"))]
        kinds: Vec<StoreKindId>,
        /// Who each series is kept under, by word in JSON (`binance`, `hyperliquid`, `tardis`, …).
        #[serde(with = "crate::wire_words::origin::vec")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<String>"))]
        venues: Vec<SeriesOrigin>,
    },
    /// One symbol's `kind=properties` records in a range, each with the timestamp it was observed at — mirrors
    /// `HistoryStore::scan_symbol_properties(venue, symbol, range)`, ts-ascending. Answered by
    /// [`Response::PropertiesRows`] (or a refusal) WHOLE: no `limit`, at most [`PROPERTIES_SCAN_CEILING`] records,
    /// refused by name above it. [`Self::PropertiesAsOf`] answers one record and not when it began, so a change
    /// between two asked instants cannot be told from none; this answers every change. Negotiated by
    /// [`FEATURE_SCAN_PROPERTIES`].
    ScanProperties {
        /// Venue partition.
        #[serde(with = "crate::wire_words::origin::text")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "String"))]
        venue: String,
        /// Symbol partition.
        symbol: String,
        /// Inclusive-range start bound (epoch-ms), `None` = unbounded.
        start: Option<i64>,
        /// Inclusive-range end bound (epoch-ms), `None` = unbounded.
        end: Option<i64>,
    },
}

// Each tag crosses a msgpack body as its code (`vike_hub_protocol::wire_code`): every variant's code is its
// declaration index, FOR GOOD (a new verb takes the next number, a retired one's stays out), so a stray call of the
// derived `Request::deserialize` on msgpack still reads the right verb. `proto/verbs_tests.rs`'s `variant_index` pins
// each number.
vike_hub_protocol::coded_enum!(Request {
    Ping = 0,
    LoadBars = 1,
    ScanQuotes = 2,
    ScanTrades = 3,
    ScanBookUpdates = 4,
    ScanDepth = 5,
    ScanCohort = 6,
    ScanPerpMetrics = 7,
    ScanTexts = 8,
    ScanChain = 9,
    ScanFinancialFacts = 10,
    ScanInstitutionalHoldings = 11,
    ScanTextScores = 12,
    ScanForecasts = 13,
    ScanEquity = 14,
    ScanExecFills = 15,
    ScanExecOrders = 16,
    PropertiesAsOf = 17,
    ListSeries = 18,
    Inventory = 19,
    ExecutionSeries = 20,
    SeriesFacts = 21,
    SeriesDays = 22,
    TradeOrdinal = 23,
    SeriesGaps = 24,
    Coverage = 25,
    Backfill = 26,
    ListBackfills = 27,
    CancelBackfill = 28,
    HistoryChannels = 29,
    GatewayStatus = 30,
    GatewayLinks = 31,
    CredentialsChanged = 32,
    ImportArchive = 33,
    FetchArchive = 34,
    SeedSeries = 35,
    VenueCatalog = 36,
    OptionsChain = 37,
    OptionsRefresh = 38,
    NewsFeed = 39,
    EconomicCalendar = 40,
    EquityCalendar = 41,
    DeleteSeries = 42,
    MarketDataSubscribe = 43,
    MarketDataUpdate = 44,
    StrategyOpen = 45,
    StrategyFundingHistory = 46,
    StrategyInputBars = 47,
    StrategySymbolFacts = 48,
    StrategyForecasts = 49,
    StrategyPerpMetrics = 50,
    CsvUpload = 51,
    CsvUploadChunk = 52,
    CsvUploadEnd = 53,
    SymbolSets = 54,
    SetSymbolSet = 55,
    DeleteSymbolSet = 56,
    InstrumentLists = 57,
    InstrumentListsOfVenues = 58,
    KeptRowsOfVenues = 59,
    RefreshInstrumentLists = 60,
    OperatorInstruments = 61,
    SplitWarnings = 62,
    LiveFamilyTokens = 63,
    ExecutionStreamOpen = 64,
    ExecutionStreams = 65,
    ExecutionAccountPositions = 66,
    ImportExecFills = 67,
    Status = 68,
    InventoryOf = 69,
    ScanProperties = 70,
});

/// The [`Response::Deleted`] payload: what one [`Request::DeleteSeries`] planned, and — unless it
/// was a dry run — what it then did.
///
/// The PLAN is always present, including on a dry run and when nothing matched. The OUTCOME is
/// `None` for a dry run, and a `Some` whose `failed` list is non-empty is a partial success: one
/// broken series is one skipped series, the rest went, and the caller exits non-zero off it. A
/// provenance REFUSAL is a [`Response::Error`] instead: nothing was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteDone {
    /// What the selector matched, with each series' coverage and provenance.
    #[serde(with = "crate::wire_words::removal_plan")]
    pub plan: RemovalPlan,
    /// What was removed. `None` iff the request was a dry run.
    #[serde(default, with = "crate::wire_words::removal_outcome_option")]
    pub outcome: Option<RemovalOutcome>,
}

/// The [`Response::BackfillDone`] payload: what one [`Request::Backfill`] actually did.
///
/// `first_timestamp`/`last_timestamp` are read BACK from the store over the requested range after the write —
/// the write-through proof, and the client's seam bookkeeping for stitching segment 2 to its live
/// tail — `None` when the range holds no bars. Failures are [`Response::Error`], never this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackfillDone {
    /// Rows the collector wrote. `0` is still a SUCCESS, and can mean more than one thing — the
    /// window was already ingested (the collectors are idempotent by commit key), or the venue had
    /// no rows in it; on dukascopy's tick lane, which counts the BARS it resampled, also that no
    /// whole bar fell inside the window.
    pub rows_written: u64,
    /// First bar ts now stored in the requested range (`None` = the range holds no bars).
    pub first_timestamp: Option<i64>,
    /// Last bar ts now stored in the requested range (`None` = the range holds no bars).
    pub last_timestamp: Option<i64>,
}

/// One RUNNING [`Request::Backfill`], as the server's registry holds it — a row of
/// [`Response::RunningBackfills`] and of [`BackfillCancelDone`].
///
/// ⚠ **Every field is what the request itself carried, or a counter the SERVER keeps.** A
/// read-scope key reads this
/// (`docs/decisions/0101-cancelling-a-backfill-is-a-control-verb-served-wherever-backfill-is.md`,
/// verdict 2), so a field naming a credential, an account or anything else the request did not
/// carry is a different verb, and is that record's reopener.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackfillRunWire {
    /// The server's own number for this request, unique for the life of the process — what tells
    /// two requests on one series apart. Never reused; it says nothing about any other server.
    pub id: u64,
    /// The venue the request named.
    #[serde(with = "crate::wire_words::origin::text")]
    pub venue: String,
    /// The symbol the request named.
    pub symbol: String,
    /// The interval the request named (`"funding"` on the funding lane).
    #[serde(with = "crate::wire_words::interval::text")]
    pub interval: String,
    /// The window's inclusive start, epoch-ms, as the request named it.
    pub start: i64,
    /// The window's inclusive end, epoch-ms, as the request named it.
    pub end: i64,
    /// The peer address of the connection that sent it, as the server sees it. ⚠ Through the
    /// deployed `ssh -L` tunnel every peer is sshd on loopback, so this says little there.
    pub peer: Option<String>,
    /// When the server began it, epoch-ms on the SERVER's clock.
    pub started_ms: i64,
    /// How long it has run, in milliseconds, by the server's monotonic clock at the moment of the
    /// answer — so a client on a different clock can still say "running for 3 h".
    pub elapsed_ms: u64,
    /// The server's name for the lane it runs on (`Klines`, `TickBars`, `Funding`,
    /// `CredentialedKlines`). Informational: [`Self::stoppable`] is what a client acts on, so a
    /// lane named in a future server needs no change here. A lane this build does not know crosses as its name
    /// (`crate::wire_words`' `backfill_lane`).
    #[serde(with = "crate::wire_words::backfill_lane::text")]
    pub lane: String,
    /// Whether a [`Request::CancelBackfill`] can stop it — whether its lane is CHUNKED and asks the
    /// stop probe between chunks. `false` is a ONE-BATCH lane ([`BACKFILL_ONE_BATCH`]).
    pub stoppable: bool,
    /// Whether an operator's cancel has been raised on it: "asked to stop", never "has stopped" —
    /// a request that has stopped is gone from the list.
    pub cancelled: bool,
    /// Chunk boundaries reached — the collector asks the stop probe once at the top of every chunk,
    /// so this counts chunks BEGUN. Always `0` on a one-batch lane. Not a percentage: the server
    /// does not know a lane's chunk count in advance.
    pub boundaries: u64,
}

/// What a [`Request::CancelBackfill`] cannot do to a request on a ONE-BATCH lane, in the words both
/// ends print. Such a lane — the keyless kline rows and the funding lane — fetches its whole window
/// in one request and commits it once, so it has no chunk boundary at which to stop; its requests
/// are LISTED by [`Request::ListBackfills`] and REFUSED by the cancel rather than pretended at
/// (the design's §8 and Q6). One spelling, in the crate below both the server and the CLI that
/// renders [`BackfillCancelDone::unstoppable`].
pub const BACKFILL_ONE_BATCH: &str = "cannot stop: one batch per request";

/// The [`Response::BackfillsCancelled`] payload: what one [`Request::CancelBackfill`] did to the
/// requests running on its series.
///
/// Both lists empty is a SUCCESS that says nothing was running on that series — the cancel is
/// idempotent, and asking twice is never an error.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackfillCancelDone {
    /// The requests whose cancel flag is now raised — by this call, or already by an earlier one.
    /// Each stops at its NEXT chunk boundary; the call did not wait for any of them, so a later
    /// [`Request::ListBackfills`] is how a caller sees them go.
    pub flagged: Vec<BackfillRunWire>,
    /// The requests on the series that NO cancel can stop: a one-batch lane, refused with
    /// [`BACKFILL_ONE_BATCH`]. Listed so the answer says what is still running, rather than
    /// implying by omission that nothing is. Their flag is NOT raised.
    pub unstoppable: Vec<BackfillRunWire>,
}

/// The [`Response::SeriesSeeded`] payload: what the server DID about one [`Request::SeedSeries`].
///
/// ⚠ **Every field here is an OUTCOME, and the request carried none of them** — the asymmetry
/// `docs/decisions/0058-a-chart-gap-fetch-is-an-observe-verb.md` rests on: the client names a
/// series, the server names the window. A client that derives a NEXT request from these numbers
/// is building the range parameter 0058's reopen list forbids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedDone {
    /// **Whether the operator armed this lane at all.** `false` = `flags.datahub_chart_seed` is
    /// unset on the server: nothing was fetched or written, and this is a SUCCESS.
    ///
    /// ⚠ A client must not treat `false` as an error — it is the default configuration. It IS worth
    /// telling the operator, because from the chart's side an unarmed server and an empty store
    /// look identical (`vike_app_core::data::stored::chart_seed::render_chart_seed_status` writes that
    /// sentence).
    pub armed: bool,
    /// **Whether this series had already been seeded by this process.** `true` = the ledger
    /// answered, no token was spent and no venue was called; `rows_written` is 0 and the timestamps
    /// describe what the store already holds. Distinct from `rows_written == 0` on a fresh seed,
    /// which means the venue was asked and the window was already ingested.
    pub repeated: bool,
    /// Rows the collector wrote (0 = the window was already ingested, or `armed`/`repeated` short
    /// -circuited the fetch — all three are success).
    pub rows_written: u64,
    /// The inclusive epoch-ms window the SERVER chose (`crate::seed::seed_range`), so a client can
    /// report what it was given. `None` only when nothing was fetched.
    pub range: Option<(i64, i64)>,
    /// First bar ts now stored in that window, read back through the served handle (`None` = the
    /// window holds no bars — an honest answer for a symbol the venue does not list).
    pub first_timestamp: Option<i64>,
    /// Last bar ts now stored in that window.
    pub last_timestamp: Option<i64>,
}

/// A server-to-client response. The `Report`/`Bars`/`Quotes`/`Trades`/`Properties` variants are the
/// compute-to-data answers; `Error` carries a server-side failure message so a client never has to
/// guess why a request did not produce its answer.
///
/// Its `JsonSchema` (`ws-schema`) leaves out, as [`Request`]'s does, every reply only the verbs a `backtester` may not
/// send are answered with (`schemars(skip)`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self")]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(rename = "Response"))]
pub enum Response {
    /// Reply to [`Request::Ping`].
    Pong,
    /// A server-side failure (invalid profile, missing strategy, data error, …), stringified.
    Error(String),
    /// Reply to [`Request::LoadBars`]: the derived OHLCV bars, ts-ascending.
    Bars(Vec<Bar>),
    /// Reply to [`Request::ScanQuotes`]: the L1 quotes, ts-ascending.
    Quotes(Vec<TickQuote>),
    /// Reply to [`Request::ScanTrades`]: the executed trades, ts-ascending.
    Trades(Vec<TickTrade>),
    /// Reply to [`Request::ScanBookUpdates`]: the raw L2 book updates, ts-ascending.
    BookUpdates(Vec<L2BookUpdate>),
    /// Reply to [`Request::ScanDepth`]: the conflating depth lane's updates, ts-ascending. ⚠ A
    /// SEPARATE variant from [`Self::BookUpdates`] on purpose — see [`Request::ScanDepth`].
    Depth(Vec<L2BookUpdate>),
    /// Reply to [`Request::ScanCohort`]: the cohort rows, ts-ascending.
    Cohort(Vec<CohortRow>),
    /// Reply to [`Request::ScanPerpMetrics`]: the perpetual-swap metric rows, ts-ascending.
    PerpMetrics(Vec<PerpMetric>),
    /// Reply to [`Request::ScanTexts`]: the texts, received-ascending (one append's rows in their
    /// written order).
    Texts(Vec<TextRow>),
    /// Reply to [`Request::ScanChain`]: the option-chain snapshot rows, ts-ascending, each
    /// snapshot's rows in the order they were written.
    Chain(Vec<ChainRow>),
    /// Reply to [`Request::ScanFinancialFacts`]: the values, knowable-ascending.
    FinancialFacts(Vec<FinancialFactRow>),
    /// Reply to [`Request::ScanInstitutionalHoldings`]: the 13F lines, knowable-ascending.
    InstitutionalHoldings(Vec<InstitutionalHoldingRow>),
    /// Reply to [`Request::ScanTextScores`]: the scores, ascending by their texts' received time
    /// (one append's rows in their written order).
    TextScores(Vec<TextScoreRow>),
    /// Reply to [`Request::ScanEquity`]: the equity samples, ts-ascending.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    Equity(Vec<EquitySample>),
    /// Reply to [`Request::ScanExecFills`]: the Tier-2 exec fill rows, ts-ascending.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecFills(Vec<ExecFillRow>),
    /// Reply to [`Request::ScanExecOrders`]: the order-lifecycle snapshots, ts-ascending (one
    /// `order_client_id` appears once per materialized step).
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecOrders(Vec<ExecOrderRow>),
    /// Reply to [`Request::StrategyForecasts`] and [`Request::ScanForecasts`]: the live strategies'
    /// published forecasts, ts-ascending.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    Forecasts(Vec<ExecForecastRow>),
    /// Reply to [`Request::PropertiesAsOf`]: the point-in-time properties, or `None`.
    ///
    /// BOXED: `SymbolProperties` is ~140 bytes and DOCUMENTED to grow, so inline it would be by far
    /// the largest variant (`clippy::large_enum_variant`). serde treats `Box<T>` / `Option<Box<T>>`
    /// transparently, so the wire shape is identical — the box is in-memory only.
    Properties(Option<Box<SymbolProperties>>),
    /// Reply to [`Request::ListSeries`]: every stored series id, sorted.
    SeriesList(
        #[serde(with = "crate::wire_words::series_ids")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<SeriesId>"))]
        Vec<SeriesId>,
    ),
    /// Reply to [`Request::Inventory`]: every stored series paired with its cheap coverage.
    Inventory(
        #[serde(with = "crate::wire_words::series_pairs")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<(SeriesId, SeriesCoverage)>"))]
        Vec<(SeriesId, SeriesCoverage)>,
    ),
    /// Reply to [`Request::ExecutionSeries`]: the window's execution series and the filters' choices.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionSeries(#[serde(with = "crate::wire_words::execution_series")] ExecutionSeries),
    /// Reply to [`Request::SeriesGaps`]: the inclusive epoch-ms gap ranges (empty = none).
    SeriesGaps(Vec<(i64, i64)>),
    /// Reply to [`Request::SeriesDays`]: the stamped days, ascending; `None` = the served store cannot say.
    SeriesDays(Option<Vec<BarDay>>),
    /// Reply to [`Request::TradeOrdinal`]: the ordinal; `None` = the series holds no live-recorded trade (no origin).
    TradeOrdinal(Option<i64>),
    /// Reply to [`Request::SeriesFacts`]: one series' coverage and the commit keys that produced
    /// it. Both halves ride whole — `SeriesCoverage` is already serde for [`Self::Inventory`].
    SeriesFacts(Box<(SeriesCoverage, Vec<String>)>),
    /// Reply to [`Request::Coverage`]: the cross-kind report, one entry per instrument, in the
    /// store's own (sorted) order. The value type is [`vike_data::InstrumentCoverage`] itself, not
    /// a wire DTO — see that module's "Why these types derive serde" — so a remote caller folds
    /// `partial_days()` over exactly the bytes a local caller folds.
    Coverage(Vec<InstrumentCoverage>),
    /// Reply to [`Request::Backfill`]: the fetch ran and the rows are IN THE STORE (write-through
    /// happens before this frame is written). See [`BackfillDone`] for the field contract; a
    /// fetch/validation failure is [`Response::Error`], never a partial `BackfillDone`.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    BackfillDone(BackfillDone),
    /// Reply to [`Request::ListBackfills`]: every `Backfill` the server is running, in the order it
    /// began them. Empty when none is.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    RunningBackfills(Vec<BackfillRunWire>),
    /// Reply to [`Request::CancelBackfill`]: which requests on the series were flagged and which no
    /// cancel can stop. See [`BackfillCancelDone`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    BackfillsCancelled(BackfillCancelDone),
    /// Reply to [`Request::HistoryChannels`]: every roster venue's rows as this server's build
    /// declares them, with the server's overlay. See [`crate::history::HistoryChannelsReport`]. A
    /// store that cannot answer the `held` half's inventory read is [`Response::Error`], the answer
    /// [`Request::Inventory`] itself gives.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    HistoryChannels(crate::history::HistoryChannelsReport),
    /// Reply to [`Request::GatewayStatus`]: every outcome, a gatewayhub that is down or stalled
    /// included. See [`crate::gateway_status::GatewayStatusReply`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    GatewayStatus(crate::gateway_status::GatewayStatusReply),
    /// Reply to [`Request::GatewayLinks`]. A store with no such table yet answers no rows; one that will not read is
    /// [`Response::Error`]. See [`crate::gateway_links::GatewayLinksReply`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    GatewayLinks(crate::gateway_links::GatewayLinksReply),
    /// Reply to [`Request::CredentialsChanged`]: every outcome, a gatewayhub that is down included. See
    /// [`crate::gateway_status::CredentialsChangedReply`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CredentialsChanged(crate::gateway_status::CredentialsChangedReply),
    /// Reply to [`Request::SeedSeries`]: what the server did. See [`SeedDone`] for the field
    /// contract — and note that an UNARMED server answers this variant rather than an
    /// [`Response::Error`], which [`FEATURE_SEED_SERIES`] argues is the point rather than a
    /// leniency. A validation or fetch FAILURE is [`Response::Error`], never a partial `SeedDone`.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    SeriesSeeded(SeedDone),
    /// Reply to [`Request::VenueCatalog`]: one venue's instruments, or the typed reason there are
    /// none. See [`crate::catalog::CatalogListing`].
    ///
    /// ⚠ **Every ROUTINE outcome is this variant, including the refusals** — an unarmed lane, a
    /// venue with no bulk list, a credentialed venue and a venue this build does not serve are all
    /// [`crate::catalog::CatalogOutcome`] values: the Data Manager asks "which venues can I
    /// refresh" every time it opens, and a stream of errors is the wrong shape for that.
    /// [`Response::Error`] is for the exceptional — a malformed venue string, or a provider that
    /// failed mid fetch.
    VenueCatalog(crate::catalog::CatalogListing),
    /// Reply to [`Request::OptionsChain`]: one underlying's chain snapshot, or the typed reason
    /// there is none. See [`crate::options::OptionsChainReply`].
    ///
    /// ⚠ **Every ROUTINE outcome is this variant, including the refusals** — an unarmed build, a
    /// venue or underlying the lane does not serve, too many expiries and a snapshot not yet landed
    /// are all [`crate::options::OptionsChainOutcome`] values, [`Response::VenueCatalog`]'s rule: the
    /// Options tool asks every second. [`Response::Error`] is for a MALFORMED request alone.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    OptionsChain(crate::options::OptionsChainReply),
    /// Reply to [`Request::OptionsRefresh`]: the underlyings the venue lists now, in the listing's order,
    /// which the lane serves from this answer on.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    OptionsRefreshed {
        /// The venue, echoed.
        #[serde(with = "crate::wire_words::origin::text")]
        venue: String,
        /// The listed underlyings, in the listing's order (most listed options first).
        underlyings: Vec<String>,
    },
    /// Reply to [`Request::NewsFeed`]: the news rows, or the typed reason there are none. See
    /// [`crate::tool_feeds::NewsReply`]. Every ROUTINE outcome is this variant, refusals included —
    /// [`Response::OptionsChain`]'s rule; [`Response::Error`] is for a MALFORMED request alone.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    NewsFeed(crate::tool_feeds::NewsReply),
    /// Reply to [`Request::EconomicCalendar`]. See [`crate::tool_feeds::CalendarEconomicReply`];
    /// [`Response::NewsFeed`]'s rule.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    EconomicCalendar(crate::tool_feeds::CalendarEconomicReply),
    /// Reply to [`Request::EquityCalendar`]: three feeds, each with its own outcome. See
    /// [`crate::tool_feeds::CalendarEquityReply`]; [`Response::NewsFeed`]'s rule.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    EquityCalendar(crate::tool_feeds::CalendarEquityReply),
    /// Reply to [`Request::DeleteSeries`]: the plan, and what it did. See [`DeleteDone`]. A
    /// provenance REFUSAL, a key-less server and an unknown kind are all [`Response::Error`] —
    /// nothing was deleted in any of those cases, and this variant never reports a run that did not
    /// happen.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    Deleted(DeleteDone),
    /// Reply to [`Request::ImportArchive`]: the PLAN, and — unless the request was a plan-only dry
    /// run — what the import half did. See [`crate::archive::ImportDone`]. A WHOLE-REQUEST refusal
    /// (an unknown format, an invalid dataset, an instrument the format cannot scale, a window over
    /// the day cap, a second concurrent import) is [`Response::Error`]; a refused DAY is a value
    /// inside this answer, because the request carried on past it.
    ///
    /// ⚠ BOXED for `clippy::large_enum_variant`: a plan carries
    /// several strings and lists. The wire shape is unchanged.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ArchiveImported(Box<crate::archive::ImportDone>),
    /// Reply to [`Request::FetchArchive`]: the plan, and what the download did when it ran. A
    /// whole-request refusal (no AWS key stored, a key the bucket refuses, a format with no download)
    /// is [`Response::Error`]; a file that failed is a value inside this answer. Boxed for
    /// [`Response::ArchiveImported`]'s reason.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ArchiveFetched(Box<crate::archive_fetch::FetchDone>),
    /// Reply to [`Request::MarketDataSubscribe`]. **POSITIONAL, and the LAST positional frame this socket
    /// will carry** — see [`crate::market`]'s module doc.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    MarketDataSubscribed {
        /// The session token, for a later [`Request::MarketDataUpdate`] on a SHORT-LIVED connection.
        session: crate::market::MarketDataSessionId,
        /// The specs now served, echoing the server's AUTHORITATIVE form — including any CLAMPED
        /// `depth_levels`. A clamp is an acceptance with a smaller number, never a refusal, which
        /// is what lets a client that asked for 200 levels LEARN it got 50.
        accepted: Vec<crate::market::MarketDataSpec>,
        /// The specs refused, each with its own typed reason.
        refused: Vec<(crate::market::MarketDataSpec, crate::market::MarketDataRefusal)>,
        /// **The server's own heartbeat period in milliseconds.**
        ///
        /// ⚠ It keeps `crate::market::MARKET_DATA_READ_TIMEOUT` from being a COMPILE-TIME contract between
        /// two independently-deployed binaries: the client arms `max(MARKET_DATA_READ_TIMEOUT, 3 ×
        /// heartbeat_ms)`. (The ACCOUNT plane's `vike_tradehub_client::liveness`'s
        /// `OBSERVE_READ_TIMEOUT` is a constant on both sides, a hazard its own doc names.)
        heartbeat_ms: u64,
    },
    /// Reply to [`Request::MarketDataUpdate`]. **POSITIONAL**, on the short-lived control connection the
    /// request arrived on — the frames themselves go to the STREAM connection.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    MarketDataUpdated {
        /// Newly-served specs, in the server's authoritative form.
        accepted: Vec<crate::market::MarketDataSpec>,
        /// Refused additions, each with its own typed reason.
        refused: Vec<(crate::market::MarketDataSpec, crate::market::MarketDataRefusal)>,
        /// The specs this update actually RELEASED — matched on their key, so a `remove` naming a
        /// spec the session never held is silently absent here rather than an error.
        released: Vec<crate::market::MarketDataSpec>,
    },
    /// One PUSHED market-data frame. Appears ONLY on a stream connection, and after
    /// [`Response::MarketDataSubscribed`] it is the only variant that appears there at all — which makes a
    /// stream reader's `match` on this variant a complete protocol, with anything else a desync.
    ///
    /// BOXED on [`Response::Properties`]'s argument: `Response` is cloned and matched on every
    /// POSITIONAL path and should not grow for a variant one kind of connection sees
    /// (`crate::market::MarketDataFrame`'s largest variant is ~128 B). The wire shape is unchanged.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    MarketData(Box<crate::market::MarketDataFrame>),
    /// Reply to [`Request::StrategyOpen`]. **POSITIONAL, and the LAST positional frame this socket will
    /// carry**: every frame after it is the tube's (`vike_market_stream::wire::StreamDown` from the
    /// daemon, `StreamUp` from the client). There is NO `Response::Strategy` frame variant: the tube's own
    /// frames are the lane's grammar, so `Response` carries no pushed strategy frame and the market-data
    /// stream's `Response::MarketData` is never sent on a strategy-lane socket.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    StrategyOpened {
        /// The daemon's name for this lane session (a log and diagnostics key, nothing else).
        session: u64,
        /// **The daemon's own heartbeat period in milliseconds**: the client arms
        /// `max(STRATEGY_LANE_READ_FLOOR, 3 x heartbeat_ms)` against the next frame, clamped into
        /// `STRATEGY_LANE_HEARTBEAT_MIN..=STRATEGY_LANE_HEARTBEAT_MAX`. A silent lane is a lost lane, and a lost lane is a
        /// `Disconnected` for the consumer's dead-man.
        heartbeat_ms: u64,
    },
    /// Reply to [`Request::CsvUpload`]: the upload is open, and the file's text may follow.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CsvUploadReady,
    /// Reply to [`Request::CsvUploadChunk`]: the bytes of the file received so far.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CsvUploadReceived {
        /// The running total.
        bytes: u64,
    },
    /// Reply to [`Request::CsvUploadEnd`]: how the file was read and what was stored. A file the
    /// decoder refuses is answered here too, with the refusal and the file's header (see
    /// [`crate::upload::CsvUploadDone`]); a refusal of the upload itself is [`Response::Error`].
    /// BOXED for `clippy::large_enum_variant`.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    CsvUploaded(Box<crate::upload::CsvUploadDone>),
    /// Reply to [`Request::SymbolSets`], [`Request::SetSymbolSet`] and [`Request::DeleteSymbolSet`]: every
    /// list the asking person sees, in the order they were first saved.
    SymbolSets(
        #[serde(with = "crate::wire_words::symbol_sets")]
        #[cfg_attr(feature = "ws-schema", schemars(with = "Vec<vike_data::datasets::SymbolSet>"))]
        Vec<vike_data::datasets::SymbolSet>,
    ),
    /// Reply to [`Request::InstrumentLists`]. See [`crate::catalog::InstrumentListsReply`].
    InstrumentLists(crate::catalog::InstrumentListsReply),
    /// Reply to [`Request::RefreshInstrumentLists`]: what each venue's refresh did, in the order asked.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    InstrumentListsRefreshed(Vec<crate::catalog::VenueRefresh>),
    /// Reply to [`Request::OperatorInstruments`]. See [`crate::catalog::OperatorInstrumentsReply`].
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    OperatorInstruments(crate::catalog::OperatorInstrumentsReply),
    /// Reply to [`Request::SplitWarnings`]: the open warnings, oldest date first. Empty is the ordinary answer.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    SplitWarnings(Vec<crate::catalog::SplitWarning>),
    /// Reply to [`Request::LiveFamilyTokens`]: every recorded family's live tokens, families in name order. Empty
    /// while the recorder has resolved none (a profile that names no family, or its first tick not yet run).
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    LiveFamilyTokens(Vec<crate::family::LiveFamilyToken>),
    /// Reply to [`Request::ExecutionStreamOpen`]. **POSITIONAL, and the LAST positional frame this socket will
    /// carry**: every frame after it is `crate::execution_stream`'s.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionStreamOpened {
        /// Every record of the journal up to it is stored; `None` is nothing stored for this journal (first
        /// contact: the publisher sends from its first record, chained from `None`). Otherwise the publisher sends
        /// from the record after it.
        stored_through: Option<u64>,
        /// That record's `recorded_ms`, so the publisher can tell a journal restored from a copy: its record
        /// at `stored_through` was recorded at another time.
        stored_through_recorded_ms: Option<i64>,
        /// The heartbeat period the datahub runs, in milliseconds: the publisher sends `Heartbeat` after this
        /// much silence.
        heartbeat_ms: u64,
    },
    /// Reply to [`Request::ExecutionStreams`]: every journal's stream the datahub keeps a cursor for.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionStreams(Vec<crate::execution_stream::ExecutionStreamStatusWire>),
    /// Reply to [`Request::ExecutionAccountPositions`]: one row per account, ordered by venue and account.
    #[cfg_attr(feature = "ws-schema", schemars(skip))]
    ExecutionAccountPositions(Vec<crate::execution_stream::ExecutionAccountPositionsWire>),
    /// A refusal the datahub DECLARED with an id ([`crate::refusals`]): the refusal FRAME
    /// (`vike_hub_protocol::refusal::HubRefusal`), only to a client that said it reads it
    /// (`vike_hub_protocol::handshake::HandshakeFrame::Reads`); any other client is answered the
    /// [`Response::Error`] it always read ([`Response::older_form`]).
    Refused(vike_hub_protocol::refusal::HubRefusal),
    /// Reply to [`Request::Status`]: the datahub's own status block. BOXED.
    Status(Box<vike_hub_protocol::status::DaemonStatus>),
    /// Reply to [`Request::ScanProperties`]: each record with the timestamp it was observed at, ts-ascending.
    PropertiesRows(Vec<(i64, SymbolProperties)>),
}

// As [`Request`]'s: every code is the declaration index, for good; `proto/wire_forms_tests.rs`'s
// `response_variant_index` pins each number.
vike_hub_protocol::coded_enum!(Response {
    Pong = 0,
    Error = 1,
    Bars = 2,
    Quotes = 3,
    Trades = 4,
    BookUpdates = 5,
    Depth = 6,
    Cohort = 7,
    PerpMetrics = 8,
    Texts = 9,
    Chain = 10,
    FinancialFacts = 11,
    InstitutionalHoldings = 12,
    TextScores = 13,
    Equity = 14,
    ExecFills = 15,
    ExecOrders = 16,
    Forecasts = 17,
    Properties = 18,
    SeriesList = 19,
    Inventory = 20,
    ExecutionSeries = 21,
    SeriesGaps = 22,
    SeriesDays = 23,
    TradeOrdinal = 24,
    SeriesFacts = 25,
    Coverage = 26,
    BackfillDone = 27,
    RunningBackfills = 28,
    BackfillsCancelled = 29,
    HistoryChannels = 30,
    GatewayStatus = 31,
    GatewayLinks = 32,
    CredentialsChanged = 33,
    SeriesSeeded = 34,
    VenueCatalog = 35,
    OptionsChain = 36,
    OptionsRefreshed = 37,
    NewsFeed = 38,
    EconomicCalendar = 39,
    EquityCalendar = 40,
    Deleted = 41,
    ArchiveImported = 42,
    ArchiveFetched = 43,
    MarketDataSubscribed = 44,
    MarketDataUpdated = 45,
    MarketData = 46,
    StrategyOpened = 47,
    CsvUploadReady = 48,
    CsvUploadReceived = 49,
    CsvUploaded = 50,
    SymbolSets = 51,
    InstrumentLists = 52,
    InstrumentListsRefreshed = 53,
    OperatorInstruments = 54,
    SplitWarnings = 55,
    LiveFamilyTokens = 56,
    ExecutionStreamOpened = 57,
    ExecutionStreams = 58,
    ExecutionAccountPositions = 59,
    Refused = 60,
    Status = 61,
    PropertiesRows = 62,
});

impl Response {
    /// The reply a client sees in this one's place when it did not say it reads the refusal frame
    /// (`reads_refusal_frame`: what its connection said, `vike_hub_protocol::handshake::reads_refusal_frame`): a
    /// refusal FRAME becomes the [`Response::Error`] it always read, worded as an older client classes it
    /// ([`crate::refusals::older_text`]). `None`: send this reply as it is. The datahub's one write of a positional
    /// reply asks it, so an older client never meets a variant it cannot decode.
    #[must_use]
    pub fn older_form(&self, reads_refusal_frame: bool) -> Option<Self> {
        match self {
            Response::Refused(refusal) if !reads_refusal_frame => {
                Some(Response::Error(crate::refusals::older_text(refusal.clone())))
            }
            _ => None,
        }
    }
}

#[path = "proto_tests.rs"]
#[cfg(test)]
mod proto_tests;
