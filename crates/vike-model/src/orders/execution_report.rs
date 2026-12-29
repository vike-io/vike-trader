//! **What the OMS states about one execution or one step of an order's life**: the FIX drop copy's
//! ExecutionReport, written by the live core right after its fold and journaled as
//! `vike_journal::JournalRecord::ExecutionReport`, so a reader of the journal needs no per-order state to
//! know an order's account, its strategy, its venue order id and its state after the event.
//!
//! - **Self-contained.** Every report carries the account, the venue, the symbol and the order as the
//!   engine holds it AFTER the event (`order`), so one record alone makes a whole row.
//! - **Ours or foreign** ([`ExecutionOwnership`]): only an order this install provably minted
//!   (`crate::orders::client_id::order_client_id_minted_by`, or one the live registry holds) carries a mount
//!   and a strategy code. A foreign execution is recorded with the account whose stream carried it and nothing
//!   else.
//! - **Pure data.** The constructors below only copy what an event, a record or a request already says.

use serde::{Deserialize, Serialize};

use crate::events::{CommissionCorrectionEvent, FillEvent, LiquiditySide, PositionSide, TradeId};
use crate::orders::client_id::{OrderClientIdStrategyCode, OrderIdKey};
use crate::orders::order::{OrderRequest, OrderType};
use crate::orders::record::{OrderRecord, OrderStatus};

/// Whether an execution belongs to this install: `Ours` when the live registry holds the order or one of this
/// install's order client id sessions minted its id, `Foreign` otherwise (another install's id, a venue-UI
/// order, a reconcile `EXT-…` id, an empty or unreadable id). Only `Ours` carries a mount and a strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExecutionOwnership {
    Ours,
    Foreign,
}

impl ExecutionOwnership {
    /// Its stable NUMBER on our own wires between our processes (`vike_hub_protocol::wire_code`), fixed for good.
    /// Exhaustive; pinned by `execution_report_tests.rs`.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            ExecutionOwnership::Ours => 1,
            ExecutionOwnership::Foreign => 2,
        }
    }

    /// The ownership whose [`ExecutionOwnership::code`] is `code`; `None` for a code this build holds no ownership for.
    #[must_use]
    pub fn from_code(code: u64) -> Option<ExecutionOwnership> {
        match code {
            1 => Some(ExecutionOwnership::Ours),
            2 => Some(ExecutionOwnership::Foreign),
            _ => None,
        }
    }

    /// Its word, the serde variant name (`Ours`, `Foreign`).
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            ExecutionOwnership::Ours => "Ours",
            ExecutionOwnership::Foreign => "Foreign",
        }
    }

    /// The ownership whose [`ExecutionOwnership::word`] is exactly `word`.
    #[must_use]
    pub fn from_word(word: &str) -> Option<ExecutionOwnership> {
        match word {
            "Ours" => Some(ExecutionOwnership::Ours),
            "Foreign" => Some(ExecutionOwnership::Foreign),
            _ => None,
        }
    }
}

/// One execution or order step, as the OMS states it right after its fold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReport {
    /// The journal record whose fold this states: the venue event's `Command`, the submit, the `MintedSubmit`.
    pub caused_by_sequence: u64,
    /// A fill's venue time (`FillEvent::timestamp`), and a commission correction's its fill's
    /// (`CommissionCorrectionEvent::timestamp`); otherwise the cause's `now_ms`.
    pub at_ms: i64,
    pub ownership: ExecutionOwnership,
    /// The account's label; `None` when nothing names it. TYPED since journal format 41's step, written as its
    /// spelling (`DEFAULT` for the unlabelled one, the bytes its `String` wrote): a word no label reads refuses the
    /// record.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::accounts::account_keys::wire_account_option"
    )]
    pub account: Option<crate::accounts::account_keys::AccountLabel>,
    /// `None` when nothing names it (no engine folded the event and no order names one): written `""` then, as the
    /// `String` it replaced wrote ([`crate::venues::venue_stated`]).
    #[serde(with = "crate::venues::venue_stated")]
    pub venue: Option<crate::Venue>,
    pub symbol: vike_marketdata::Symbol,
    /// The order, by its key in the core's table: written as its text, through that table's scope.
    pub order_client_id: OrderIdKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue_order_id: Option<crate::OrderVenueId>,
    /// The mount the id's strategy code names among the core's mounts; `None` for an order no mount placed,
    /// and for a code no current mount carries (then [`Self::strategy_code`] still names it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_id: Option<crate::MountId>,
    /// The strategy code a v2 id of ours carries (never `0000`): what names a mount removed before the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy_code: Option<OrderClientIdStrategyCode>,
    /// The order AFTER the fold; `None` when the engine holds no such order and no request is in hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<ExecutionReportOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<ExecutionReportFill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commission_correction: Option<ExecutionReportCommissionCorrection>,
    /// The refusal as it travels (decision 0319), when the event carried one (`crate::events::OrderRejected::error`):
    /// its id and typed params, whoever refused: the gate for a deny, the venue for a reject or a refused cancel or
    /// modify, the core for a terminal it made up. A report carries no words (SPEC_NO_TEXT §5, the 4c step: its
    /// `reason` is gone). `None` when the event carries none; skipped while `None`, so a report without one keeps its
    /// bytes, and read by `vike_errors::error_or_none`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "vike_errors::error_or_none",
        serialize_with = "vike_errors::code_serde::nested::option::serialize"
    )]
    pub error: Option<vike_errors::NestedError>,
    /// Why the order ended, when the event is a cancel ([`crate::events::OrderCanceled::cause`]); `None` for every
    /// other report. Skipped while `None`, so every other report keeps its bytes; the execution stream stores the code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_cause: Option<crate::events::CancelCause>,
}

/// An order's terms and state after a fold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReportOrder {
    pub side: i32,
    pub qty: f64,
    pub order_type: OrderType,
    pub status: OrderStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_price: Option<f64>,
    pub filled_qty: f64,
    pub average_fill_price: f64,
}

impl ExecutionReportOrder {
    /// The order as the engine's record holds it.
    pub fn of_record(record: &OrderRecord) -> Self {
        let r = &record.request;
        ExecutionReportOrder {
            side: r.side,
            qty: r.qty,
            order_type: r.order_type.clone(),
            status: record.status,
            price: r.price,
            trigger_price: r.trigger_price,
            filled_qty: record.filled_qty,
            average_fill_price: record.average_fill_price,
        }
    }

    /// An order the engine never registered (a deny), from the request in hand: nothing filled.
    pub fn of_request(request: &OrderRequest, status: OrderStatus) -> Self {
        ExecutionReportOrder {
            side: request.side,
            qty: request.qty,
            order_type: request.order_type.clone(),
            status,
            price: request.price,
            trigger_price: request.trigger_price,
            filled_qty: 0.0,
            average_fill_price: 0.0,
        }
    }
}

/// One fill, as the venue reported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReportFill {
    /// The venue's execution id, the fill's own (a paper id written as its text in the table in scope).
    pub trade_id: TradeId,
    pub side: i32,
    pub qty: f64,
    pub price: f64,
    pub commission: f64,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::asset_stated")]
    pub commission_asset: Option<crate::Asset>,
    pub liquidity_side: LiquiditySide,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_price: Option<f64>,
    pub position_side: PositionSide,
    /// The quote currency of the fill's symbol when the engine BOOKED the fill through a rate (decision 0243 item 6,
    /// phase 4): set only by the live core's report builder, after the fold, never by the venue (a `FillEvent` is the
    /// venue's word, written ahead of the fold). `None` for a symbol quoted in the account's own money, a dropped fill
    /// and one with no usable rate. Skipped when `None`, so an unstamped fill keeps every byte it had.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::asset_stated")]
    pub quote_currency: Option<crate::Asset>,
    /// Account-currency units per one unit of [`Self::quote_currency`], the factor the fold booked the fill at
    /// ([`crate::AccountPerQuote`]'s number: multiply, never divide). `Some` exactly when `quote_currency` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_per_quote: Option<f64>,
}

impl ExecutionReportFill {
    /// A copy of the fill's own: nothing rendered, and no rate (the report builder stamps one after the fold).
    pub fn of_fill(fill: &FillEvent) -> Self {
        ExecutionReportFill {
            trade_id: fill.trade_id.clone(),
            side: fill.side,
            qty: fill.last_qty,
            price: fill.last_price,
            commission: fill.commission,
            commission_asset: fill.commission_asset,
            liquidity_side: fill.liquidity_side,
            mark_price: fill.mark_price,
            position_side: fill.position_side,
            quote_currency: None,
            account_per_quote: None,
        }
    }
}

/// A later correction of a fill's commission (decision 0238): how much MORE the execution cost, and the corrected fill's
/// price, at which an inverse contract's commission enters the ledger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionReportCommissionCorrection {
    /// The corrected fill's trade id, as [`ExecutionReportFill::trade_id`].
    pub corrects_trade_id: TradeId,
    pub commission: f64,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::asset_stated")]
    pub commission_asset: Option<crate::Asset>,
    pub price: f64,
}

impl ExecutionReportCommissionCorrection {
    /// A copy of the correction's own, as [`ExecutionReportFill::of_fill`].
    pub fn of_adjustment(adjustment: &CommissionCorrectionEvent) -> Self {
        ExecutionReportCommissionCorrection {
            corrects_trade_id: adjustment.trade_id.clone(),
            commission: adjustment.extra_commission,
            commission_asset: adjustment.commission_asset,
            price: adjustment.last_price,
        }
    }
}

#[cfg(test)]
#[path = "execution_report_tests.rs"]
mod tests;
