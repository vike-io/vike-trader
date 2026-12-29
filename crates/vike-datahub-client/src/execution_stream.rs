//! The EXECUTION STREAM's frames: the FIX drop copy a tradehub sends its datahub after
//! [`Request::ExecutionStreamOpen`](crate::proto::Request::ExecutionStreamOpen), and the datahub's two answers.
//!
//! The tradehub sends every execution and order-lifecycle event its OMS journaled, each record self-contained
//! (the order's state AFTER the event, its account and its mount ride on it) and numbered by its journal
//! sequence. The datahub stores each one idempotently, keeps one cursor per journal and asks "everything since
//! N" after a gap. So neither end holds per-order state, and the tradehub never waits on the datahub.
//!
//! # The grammar after the open
//!
//! The open's reply ([`Response::ExecutionStreamOpened`](crate::proto::Response::ExecutionStreamOpened)) is the
//! last positional frame the socket carries, as the strategy lane's is. After it the tradehub sends only
//! [`ExecutionStreamUp`] and the datahub only [`ExecutionStreamDown`], each one length-prefixed frame
//! (`vike_hub_protocol::frame`) in the form the open negotiated (`ExecutionStreamOpenedInfo::codec`). The datahub
//! reads an up frame under
//! [`EXECUTION_STREAM_FRAME_CEILING_BYTES`](crate::proto::EXECUTION_STREAM_FRAME_CEILING_BYTES).
//!
//! # Numbers, not text, in a msgpack frame
//!
//! A frame's tags and a closed vocabulary's words (a venue, an ownership, an order type and status, a liquidity
//! side, a position side) cross a msgpack body as their codes (`vike_hub_protocol::wire_code`), and a JSON body
//! (a golden, an older datahub's connection) keeps their words. A NAME (a symbol, an account, a mount, an asset) and
//! an order client id cross a msgpack body as a number DECLARED ONCE PER CONNECTION by an
//! [`ExecutionStreamUp::Names`] frame put before the first frame that uses it ([`names`]'s module doc); a journal id
//! crosses as its sixteen bytes. What stays text says what it is: a venue's own ids, and words for a person.
//!
//! # Sequence numbers
//!
//! - [`ExecutionRecordWire::sequence`] is the journal record's own sequence. It strictly rises and is NOT
//!   contiguous, because a record that is no execution is not sent.
//! - [`ExecutionRecordWire::previous_sequence`] is the sequence of the record sent before it. The first record
//!   after an open carries the open reply's `stored_through`, and the first after [`ExecutionStreamDown::Resend`]
//!   carries its `after_sequence`: "since N" is exclusive.
//! - **The chain START is `None`, and only while nothing is stored.** A journal's first record is sequence 0, so no
//!   number can mean "nothing before it": a datahub that holds nothing of a journal answers the open with
//!   `stored_through: None`, the first record sent then carries `previous_sequence: None`, and a `Resend` from
//!   nothing says `after_sequence: None`. The datahub takes a `None` record as the chain's start ONLY while it holds
//!   nothing of that journal; once it holds anything, `None` is a mismatch like any other.
//! - The datahub checks `previous_sequence` against the last record it received. On a mismatch it drops the
//!   rest of the frame and answers `Resend { after_sequence: stored_through }`.
//! - [`ExecutionStreamDown::Stored`] says every record up to its sequence is in the store, or was skipped by a
//!   stated rule (a symbol the store cannot name, a forecast below the disk floor, a [`ExecutionStreamUp::Gap`]).
//!   It is the tradehub's new journal floor.
//!
//! # Versioning
//!
//! The verbs are negotiated by [`FEATURE_EXECUTION_STREAM`](crate::proto::FEATURE_EXECUTION_STREAM) (decision
//! 0112): a client refuses LOCALLY, in words and sending nothing, a datahub that does not advertise it. Inside
//! the stream a field added to a struct here is `#[serde(default)]` and skipped when empty (no
//! `deny_unknown_fields`, the crate's rule), and a new [`ExecutionRecordBodyWire`] kind gets its own feature
//! string: a publisher facing a datahub without it sends nothing past the first such record, so the floor
//! holds. The goldens are `fixtures/datahub_wire/v1_execution_stream_*.jsonl`, read by
//! `tests/execution_stream_wire.rs`.
//!
//! # Names
//!
//! A struct here takes its compiled twin's name plus `Wire`. The two frame enums have no compiled twin, so
//! they follow the tube's `StreamUp` / `StreamDown`. An account's open position ([`AccountPosition`]) and a report's
//! ownership ([`ExecutionOwnership`]) ride as their compiled types, each through this wire's own field form
//! (`positions`, `ownership`), never their global serde. Every string is the stored row's spelling (an order's
//! `status` is `OrderStatus::as_str`'s word), so the datahub maps a record to its rows with no table: a code is
//! read back into that word where the frame is decoded.

pub mod names;

use serde::{Deserialize, Serialize};
use vike_model::events::{LiquiditySide, PositionSide};
use vike_model::orders::ExecutionOwnership;
use vike_model::{AccountPosition, OrderStatus, OrderType, Venue};

/// The digits of a journal id: 32 lowercase hex, the identity of one journal DIRECTORY. It is the id the
/// journal's own `execution_stream.json` holds (`vike_journal::JournalExecutionStream`'s `journal_id`), minted
/// once as 16 random bytes in hex by `vike_journal::JournalExecutionStream::mint_journal_id`, the one mint the
/// tradehub's publisher and the core's boot both call.
pub const EXECUTION_STREAM_JOURNAL_ID_DIGITS: usize = 32;

/// A frame the TRADEHUB sends after the open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum ExecutionStreamUp {
    /// Records in ascending sequence, at most
    /// [`EXECUTION_STREAM_RECORDS_PER_FRAME`](crate::proto::EXECUTION_STREAM_RECORDS_PER_FRAME), chained by
    /// their `previous_sequence`.
    Records(Vec<ExecutionRecordWire>),
    /// The journal no longer holds what the datahub lacks (it was pruned past the hold): the records after
    /// `after_sequence` and before `resumes_at_sequence` are lost, and the next record chains from
    /// `after_sequence`. The datahub records the gap and says it at ERROR.
    Gap {
        /// The datahub's `stored_through` when the gap was found.
        after_sequence: u64,
        /// The journal's oldest record: the first one the stream still holds.
        resumes_at_sequence: u64,
        /// The time of the last record the datahub stored, when it said one.
        lost_from_ms: Option<i64>,
        /// The time of the journal's oldest record.
        lost_to_ms: Option<i64>,
    },
    /// Nothing to send for [`EXECUTION_STREAM_HEARTBEAT`](crate::proto::EXECUTION_STREAM_HEARTBEAT): the
    /// journal's newest durable record, so the datahub can say how far behind it is.
    Heartbeat {
        /// The newest DURABLE record of the journal.
        head_sequence: u64,
    },
    /// The names the next frames number, declared once per connection, before the first frame that uses one
    /// ([`names`]'s module doc). Only a msgpack connection sends it; it takes no sequence and is never acknowledged.
    Names(ExecutionNamesWire),
}

vike_hub_protocol::coded_enum!(ExecutionStreamUp { Records = 0, Gap = 1, Heartbeat = 2, Names = 3 });

/// A frame the DATAHUB sends after the open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum ExecutionStreamDown {
    /// The acknowledgement: every record up to `through_sequence` is in the store (or skipped by a stated
    /// rule). The tradehub's new journal floor.
    Stored {
        /// The last record stored.
        through_sequence: u64,
    },
    /// "Everything since N": resend from the record after `after_sequence` (exclusive).
    Resend {
        /// The last record the datahub holds; the next record sent chains from it. `None`: it holds nothing of the
        /// journal, so the resend starts at its first record and chains from `None`.
        after_sequence: Option<u64>,
    },
}

vike_hub_protocol::coded_enum!(ExecutionStreamDown { Stored = 0, Resend = 1 });

/// **What one [`ExecutionStreamUp::Names`] frame declares**: each name's number on this connection and the order keys'
/// rows and foreign ids. A reader holds what it was told for the connection's life (a `Resend` reuses it) and refuses a
/// number it was not told ([`names::ExecutionNamesIn`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionNamesWire {
    /// `(number, name)`: a symbol, an account, a mount or an asset, numbered from 1 on each connection, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<(u32, String)>,
    /// The order keys' session rows and foreign ids, as the gatewayhub's trade lease declares them.
    #[serde(
        default,
        skip_serializing_if = "vike_model::orders::client_id::OrderKeyDeclarations::is_empty"
    )]
    pub orders: vike_model::orders::client_id::OrderKeyDeclarations,
}

/// One journal record the stream carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionRecordWire {
    /// The journal record's own sequence (`vike_journal::record_sequence`).
    pub sequence: u64,
    /// The sequence of the record sent before this one, or the `N` the stream resumed from; `None` for the chain's
    /// start, the first record sent while the datahub holds nothing of the journal.
    pub previous_sequence: Option<u64>,
    /// The journal record's `now_ms`: when vike recorded it.
    pub recorded_ms: i64,
    /// What the record says.
    pub body: ExecutionRecordBodyWire,
}

/// What one streamed record says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub enum ExecutionRecordBodyWire {
    /// What the OMS stated after one event: an execution, an order's new state, or both. BOXED for
    /// `clippy::large_enum_variant`; the wire shape is unchanged.
    Report(Box<ExecutionReportWire>),
    /// A forecast a live strategy published.
    Forecast(ExecutionForecastWire),
    /// Reports the boot could neither regenerate nor rule out: the executions in the window may be incomplete.
    Unverified(ExecutionUnverifiedWire),
    /// Every account's open positions at a tradehub boot, or why they are unknown: the statement an account's
    /// window opens from (`vike_journal::JournalRecord::PositionSnapshot`). Its time is the record's `recorded_ms`.
    /// It rides [`FEATURE_EXECUTION_STREAM`](crate::proto::FEATURE_EXECUTION_STREAM) with no feature of its own: no
    /// build that streams had shipped when it was added.
    PositionSnapshot(ExecutionPositionSnapshotWire),
}

vike_hub_protocol::coded_enum!(ExecutionRecordBodyWire {
    Report = 0,
    Forecast = 1,
    Unverified = 2,
    PositionSnapshot = 3,
});

/// A tradehub boot's position snapshot: one row per account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionPositionSnapshotWire {
    /// Every account the boot's core knew of.
    pub accounts: Vec<ExecutionPositionSnapshotAccountWire>,
}

/// One account of a position snapshot (`vike_journal::JournalPositionSnapshotAccount`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionPositionSnapshotAccountWire {
    /// The venue's roster slug.
    #[serde(with = "venue::text")]
    pub venue: String,
    /// The account, in the `account` column's spelling (`DEFAULT` for the unlabelled one).
    #[serde(with = "names::name")]
    pub account: String,
    /// Its open positions, each on the account's venue; empty with no [`Self::unknown`]: flat.
    #[serde(default, skip_serializing_if = "Vec::is_empty", with = "positions")]
    pub positions: Vec<AccountPosition>,
    /// Why the tradehub could not know them, in words; `None` when [`Self::positions`] is the account's book.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
}

/// **One account's position snapshot as the datahub stores it**, the answer of
/// [`Request::ExecutionAccountPositions`](crate::proto::Request::ExecutionAccountPositions): the latest at or before
/// the asked time, per account (a `vike_secrets::execution_streams::ExecutionAccountPositionsRow`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionAccountPositionsWire {
    /// Which of the datahub's journals it was journaled in (`execution_stream`'s `generation`).
    pub generation: i64,
    /// Its journal sequence: with [`Self::generation`], what splits the account's stream rows into before and after
    /// it (`vike_data::ExecFillRow::after_position_snapshot`).
    pub sequence: u64,
    /// When the tradehub took it (the record's `recorded_ms`).
    pub as_of_ms: i64,
    /// The venue's roster slug.
    pub venue: String,
    /// The account, in the `account` column's spelling.
    pub account: String,
    /// Its open positions then, each on the account's venue; empty with no [`Self::unknown`]: flat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<AccountPosition>,
    /// Why the tradehub could not know them; `None` when [`Self::positions`] is the account's book.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
}

/// The OMS's report of one event, self-contained: the datahub writes its rows from this record alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReportWire {
    /// The journal record whose fold this states: the venue event's command, the submit, the minted submit.
    pub caused_by_sequence: u64,
    /// A fill's venue time, and a commission correction's its fill's; otherwise the cause's `now_ms`.
    pub at_ms: i64,
    /// Ours or foreign, decided by the tradehub from the order client id alone. Only an
    /// [`ExecutionOwnership::Ours`] report carries a mount.
    #[serde(with = "ownership")]
    pub ownership: ExecutionOwnership,
    /// The account, in the `account` column's spelling (`DEFAULT` for the unlabelled one); `None` when no
    /// record names it.
    #[serde(with = "names::name_option")]
    pub account: Option<String>,
    /// The venue's roster slug.
    #[serde(with = "venue::text")]
    pub venue: String,
    /// The instrument's user name; the store name is the datahub's.
    #[serde(with = "names::name")]
    pub symbol: String,
    /// The order client id the event names; empty for a fill the venue gave none.
    #[serde(with = "names::order_id")]
    pub order_client_id: String,
    /// The venue's own order id, when the OMS knows it.
    pub venue_order_id: Option<String>,
    /// The strategy mount the order client id names; `None` for an order no strategy placed.
    #[serde(with = "names::name_option")]
    pub mount_id: Option<String>,
    /// The order AFTER the fold; `None` when the OMS holds no such order.
    pub order: Option<ExecutionReportOrderWire>,
    /// The execution, for a fill.
    pub fill: Option<ExecutionReportFillWire>,
    /// The commission correction, for a commission adjustment (decision 0238).
    pub commission_correction: Option<ExecutionReportCommissionCorrectionWire>,
}

/// The wire form of what the OMS journaled, every word in the stored row's spelling. The report's `error` and
/// `cancel_cause` ride the order (the `exec_order` row stores them), and its `strategy_code` does not ride at all: the
/// publisher has already named a removed mount from it (`vike_secrets::strategy_code::strategy_name_for`) into
/// `mount_id`. Its order client id and its trade ids are rendered through `sessions`, the table the report's keys are
/// in (the reader's of the journal).
impl ExecutionReportWire {
    pub fn of(
        report: &vike_model::orders::ExecutionReport,
        sessions: &vike_order_sessions::OrderSessions,
    ) -> Self {
        ExecutionReportWire {
            caused_by_sequence: report.caused_by_sequence,
            at_ms: report.at_ms,
            ownership: report.ownership,
            account: report.account.map(|a| a.to_string()),
            venue: report.venue.map_or("", vike_model::Venue::word).to_owned(),
            symbol: report.symbol.as_str().to_owned(),
            order_client_id: sessions.render(report.order_client_id).as_str().to_owned(),
            venue_order_id: report.venue_order_id.as_ref().map(|v| v.as_str().to_owned()),
            mount_id: report.mount_id.map(|m| m.name().to_owned()),
            order: report.order.as_ref().map(|o| ExecutionReportOrderWire {
                side: o.side,
                qty: o.qty,
                order_type: o.order_type.as_str().to_owned(),
                status: o.status.as_str().to_owned(),
                price: o.price,
                trigger_price: o.trigger_price,
                filled_qty: o.filled_qty,
                average_fill_price: o.average_fill_price,
                error: report
                    .error
                    .map(vike_errors::NestedError::written)
                    .map(vike_errors::KeptError::from),
                cancel_cause: report
                    .cancel_cause
                    .as_ref()
                    .map(vike_model::events::CancelCause::code),
            }),
            fill: report.fill.as_ref().map(|f| ExecutionReportFillWire {
                trade_id: f.trade_id.text_in(sessions).as_str().to_owned(),
                side: f.side,
                qty: f.qty,
                price: f.price,
                commission: f.commission,
                commission_asset: vike_model::asset_word(&f.commission_asset).to_string(),
                liquidity_side: f.liquidity_side.to_string(),
                mark_price: f.mark_price,
                // the materializer's spelling: a one-way fill stores no position side
                position_side: (f.position_side != PositionSide::Both)
                    .then(|| f.position_side.to_string()),
                quote_currency: f.quote_currency.map(|q| q.word().to_string()),
                account_per_quote: f.account_per_quote,
            }),
            commission_correction: report.commission_correction.as_ref().map(|c| {
                ExecutionReportCommissionCorrectionWire {
                    corrects_trade_id: c.corrects_trade_id.text_in(sessions).as_str().to_owned(),
                    commission: c.commission,
                    commission_asset: vike_model::asset_word(&c.commission_asset).to_string(),
                    price: c.price,
                }
            }),
        }
    }
}

/// An order's state after the fold: an `exec_order` row's fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReportOrderWire {
    /// `+1` buy, `-1` sell.
    pub side: i32,
    /// The order's quantity.
    pub qty: f64,
    /// `OrderType::as_str`'s word.
    #[serde(with = "order_type::text")]
    pub order_type: String,
    /// `OrderStatus::as_str`'s word.
    #[serde(with = "order_status::text")]
    pub status: String,
    /// The limit price; `None` for a market order.
    pub price: Option<f64>,
    /// The stop or trigger price; `None` when the order has none.
    pub trigger_price: Option<f64>,
    /// How much of it has filled.
    pub filled_qty: f64,
    /// The average price of what filled.
    pub average_fill_price: f64,
    /// The refusal as it travels (decision 0319, `vike_model::orders::ExecutionReport::error`): its id and typed
    /// params, whoever refused (the risk gate for `DENIED`, the venue for `REJECTED`, the core for a terminal it made
    /// up). A report carries no words (SPEC_NO_TEXT §5): a reader of an older frame ignores its `reason` key. Absent
    /// when the report carries none; an error this build cannot read is `None` (`vike_errors::error_or_none`). Its
    /// words are KEPT (`vike_errors::KeptError`, the `ErrorCode`'s bytes): the datahub holds a window of records until the store took
    /// it, retried while it refuses, and the row it writes must not say `<evicted>`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::option::serialize"
    )]
    pub error: Option<vike_errors::KeptError>,
    /// Why the order ended, when the report is a cancel's (`vike_model::orders::ExecutionReport::cancel_cause`): its
    /// code, `vike_model::events::CancelCause::code` (a number on the wire). Absent from every other report; an older
    /// datahub ignores the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_cause: Option<u8>,
}

/// One execution: an `exec_fill` row's fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReportFillWire {
    /// The venue's execution id.
    pub trade_id: String,
    /// `+1` buy, `-1` sell.
    pub side: i32,
    /// The quantity this execution filled.
    pub qty: f64,
    /// Its price.
    pub price: f64,
    /// Its commission, in `commission_asset`.
    pub commission: f64,
    /// The fee's currency; empty when the venue did not say.
    #[serde(with = "names::name")]
    pub commission_asset: String,
    /// `maker`, `taker`, or empty when the venue did not say.
    #[serde(with = "liquidity_side::text")]
    pub liquidity_side: String,
    /// The venue's mark price at the fill, when it said one.
    pub mark_price: Option<f64>,
    /// The hedge leg, `LONG` or `SHORT`; `None` for a one-way fill.
    #[serde(with = "position_side::text_option")]
    pub position_side: Option<String>,
    /// The currency the fill's symbol is quoted in, when the engine booked it at a rate
    /// (`vike_model::orders::ExecutionReportFill::quote_currency`, decision 0243 item 6). Absent on every other fill; an
    /// older datahub ignores the key.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "names::name_option")]
    pub quote_currency: Option<String>,
    /// The account units per one unit of `quote_currency` the engine booked the fill at, with it or not at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_per_quote: Option<f64>,
}

/// A commission correction (decision 0238): what `ExecFillRow::commission_correction_row` writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReportCommissionCorrectionWire {
    /// The execution id of the fill it restates.
    pub corrects_trade_id: String,
    /// How much more the execution's commission is than its fill carried, in total.
    pub commission: f64,
    /// The currency of `commission`; empty when the venue did not say.
    #[serde(with = "names::name")]
    pub commission_asset: String,
    /// The corrected fill's price: an inverse contract's commission enters the ledger at it.
    pub price: f64,
}

/// A forecast a live strategy published (`JournalRecord::Forecast`'s payload). Its decision time is the
/// record's `recorded_ms`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionForecastWire {
    /// The mount that published it.
    #[serde(with = "names::name")]
    pub mount_id: String,
    /// The venue it names.
    #[serde(with = "venue::text")]
    pub venue: String,
    /// The symbol it names.
    #[serde(with = "names::name")]
    pub symbol: String,
    /// The forecast, in the strategy's own unit.
    pub value: f64,
    /// How far ahead it looks, in milliseconds.
    pub horizon_ms: i64,
    /// How sure the strategy said it was, in `[0, 1]`; `None` when it did not say.
    pub confidence: Option<f64>,
}

/// Reports a boot could not regenerate (a restore that did not refold, a waker in the window, an order
/// outside the restore's base): the executions of the window may be incomplete.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionUnverifiedWire {
    /// The journal the window belongs to (a moved-aside predecessor's own, when it is its).
    #[serde(with = "journal_id")]
    pub journal_id: String,
    /// The last record whose reports are known whole.
    pub after_sequence: u64,
    /// The last record of the window.
    pub through_sequence: u64,
    /// When the window starts: the `now_ms` of the first record after `after_sequence`. `None` only when that
    /// record could not be read (a moved-aside journal's unreadable rest), as [`ExecutionStreamUp::Gap`]'s twin.
    pub from_ms: Option<i64>,
    /// When the window ends: the `now_ms` of the record at `through_sequence`. `None` only when that record could
    /// not be read.
    pub to_ms: Option<i64>,
    /// The orders whose reports may be missing, when the boot can name them.
    #[serde(with = "names::order_id_vec")]
    pub order_client_ids: Vec<String>,
    /// Why, in words.
    pub reason: String,
}

/// One journal's stream, as [`Request::ExecutionStreams`](crate::proto::Request::ExecutionStreams) answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionStreamStatusWire {
    /// The journal's id.
    pub journal_id: String,
    /// The tradehub's identity line, as its open stated it.
    pub tradehub: String,
    /// Every record up to it is stored; `None` when nothing is.
    pub stored_through: Option<u64>,
    /// When the datahub last stored a window.
    pub last_stored_ms: Option<i64>,
    /// Whether a tradehub is streaming this journal now.
    pub connected: bool,
    /// The windows the datahub knows it lacks.
    pub gaps: Vec<ExecutionStreamGapWire>,
}

/// A window of a journal the datahub knows it lacks: an `execution_stream_gap` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionStreamGapWire {
    /// `pruned` (the journal pruned it past the hold) or `unverified` (a boot could not regenerate it).
    pub kind: String,
    /// The last record known whole before the window.
    pub after_sequence: u64,
    /// The first record after the window.
    pub resumes_at_sequence: u64,
    /// When the window starts, when known.
    pub lost_from_ms: Option<i64>,
    /// When the window ends, when known.
    pub lost_to_ms: Option<i64>,
    /// When the datahub recorded the gap.
    pub noted_ms: i64,
    /// Why, in the words of whoever found it (an unverified window's boot). Absent for a pruned window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The orders whose executions the window may lack, when the boot could name them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order_client_ids: Vec<String>,
}

/// Refuse a journal id that is not [`EXECUTION_STREAM_JOURNAL_ID_DIGITS`] lowercase hex digits. Both ends name
/// this one rule: the client before it sends the open, the datahub before the id reaches a commit key.
pub fn validate_journal_id(journal_id: &str) -> Result<(), String> {
    let hex = journal_id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if journal_id.len() == EXECUTION_STREAM_JOURNAL_ID_DIGITS && hex {
        Ok(())
    } else {
        Err(format!(
            "a journal id is {EXECUTION_STREAM_JOURNAL_ID_DIGITS} lowercase hex digits, and this one is not \
             ({} bytes)",
            journal_id.len()
        ))
    }
}

// ---- The stream's field forms (the module doc's "Numbers, not text"): a code in msgpack, the word in JSON --------

vike_hub_protocol::vocabulary! {
    /// A venue's roster slug.
    mod venue: Venue as "venue" {
        code: |v: &Venue| u64::from(v.code()),
        from_code: |c: u64| u8::try_from(c).ok().and_then(Venue::from_code),
        word: |v: &Venue| v.word().to_owned(),
        from_word: Venue::from_word,
    }
}

vike_hub_protocol::vocabulary! {
    /// A report's ownership.
    mod ownership: ExecutionOwnership as "execution ownership" {
        code: |o: &ExecutionOwnership| u64::from(o.code()),
        from_code: ExecutionOwnership::from_code,
        word: |o: &ExecutionOwnership| o.word().to_owned(),
        from_word: ExecutionOwnership::from_word,
    }
}

vike_hub_protocol::vocabulary! {
    /// An order type, `OrderType::as_str`'s word (an unrecognised one crosses as its text).
    mod order_type: OrderType as "order type" {
        code: |t: &OrderType| t.code().map_or(u64::MAX, u64::from),
        from_code: |c: u64| u8::try_from(c).ok().and_then(OrderType::from_code),
        word: |t: &OrderType| t.as_str().to_owned(),
        from_word: |w: &str| OrderType::KNOWN.iter().find(|k| k.as_str() == w).cloned(),
    }
}

vike_hub_protocol::vocabulary! {
    /// An order status, `OrderStatus::as_str`'s word.
    mod order_status: OrderStatus as "order status" {
        code: |s: &OrderStatus| u64::from(s.code()),
        from_code: OrderStatus::from_code,
        word: |s: &OrderStatus| s.as_str().to_owned(),
        from_word: OrderStatus::parse,
    }
}

vike_hub_protocol::vocabulary! {
    /// A fill's liquidity side, `maker`, `taker` or `""`.
    mod liquidity_side: LiquiditySide as "liquidity side" {
        code: |s: &LiquiditySide| u64::from(s.code()),
        from_code: |c: u64| u8::try_from(c).ok().and_then(LiquiditySide::from_code),
        word: |s: &LiquiditySide| s.to_string(),
        from_word: LiquiditySide::from_word,
    }
}

vike_hub_protocol::vocabulary! {
    /// A hedge leg, `BOTH`, `LONG` or `SHORT`.
    mod position_side: PositionSide as "position side" {
        code: |s: &PositionSide| u64::from(s.code()),
        from_code: |c: u64| u8::try_from(c).ok().and_then(PositionSide::from_code),
        word: |s: &PositionSide| s.to_string(),
        from_word: PositionSide::from_word,
    }
}

/// An [`AccountPosition`] as this wire writes it: its own fields in their order (its JSON byte for byte), the symbol a
/// name and the side a code in msgpack.
#[derive(Serialize, Deserialize)]
struct AccountPositionWire {
    #[serde(with = "names::name")]
    symbol: String,
    #[serde(with = "position_side")]
    position_side: PositionSide,
    size: f64,
    average_price: f64,
}

/// A snapshot account's positions through [`AccountPositionWire`].
mod positions {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::{AccountPosition, AccountPositionWire};

    pub(super) fn serialize<S: Serializer>(
        positions: &[AccountPosition],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(positions.iter().map(|p| AccountPositionWire {
            symbol: p.symbol.clone(),
            position_side: p.position_side,
            size: p.size,
            average_price: p.average_price,
        }))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<AccountPosition>, D::Error> {
        let wire = Vec::<AccountPositionWire>::deserialize(d)?;
        Ok(wire
            .into_iter()
            .map(|p| AccountPosition {
                symbol: p.symbol,
                position_side: p.position_side,
                size: p.size,
                average_price: p.average_price,
            })
            .collect())
    }
}

/// A journal id: its sixteen bytes as two `u64` (high, low) in a binary form, its 32 hex digits in a readable one. An
/// id that is not [`validate_journal_id`]'s shape crosses as the text it is (the datahub keeps such a window under
/// the stream's own journal).
mod journal_id {
    use serde::de::{self, SeqAccess, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S: Serializer>(id: &str, s: S) -> Result<S::Ok, S::Error> {
        match u128::from_str_radix(id, 16) {
            Ok(n) if !s.is_human_readable() && super::validate_journal_id(id).is_ok() => {
                ((n >> 64) as u64, n as u64).serialize(s)
            }
            _ => s.serialize_str(id),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        if d.is_human_readable() {
            return String::deserialize(d);
        }
        d.deserialize_any(Id)
    }

    struct Id;

    impl<'de> Visitor<'de> for Id {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a journal id's two u64 or its text")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<String, A::Error> {
            let mut half = || -> Result<u64, A::Error> {
                // not-a-refusal: a peer program wrote a short journal id, no person's input
                seq.next_element()?.ok_or_else(|| de::Error::custom("a journal id is two u64"))
            };
            let (high, low) = (half()?, half()?);
            Ok(format!("{high:016x}{low:016x}"))
        }

        fn visit_str<E: de::Error>(self, text: &str) -> Result<String, E> {
            Ok(text.to_owned())
        }

        fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<String, E> {
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| E::invalid_value(de::Unexpected::Bytes(bytes), &self))
        }
    }
}
