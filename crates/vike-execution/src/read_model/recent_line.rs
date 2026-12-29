//! **What one recent-events line is, typed** ([`RecentLine`], the twin the core keeps beside each line of its ring),
//! and **THE line format** ([`RecentLineWords`]): the one place a line's words are spelled. The core renders each ring
//! line through it (`vike_core`'s `note_event`, by [`RecentLine::write_to`]) and a reader renders a twin it read off
//! the wire through it (`vike_tradehub_client::wire::RecentNoteWire::line`), so the two cannot drift: a line equals its
//! twin's rendering, which is how a reader finds each line's twin, and why the twin alone can say the line once the
//! wire stops carrying the text.

use std::fmt::{self, Display};
use std::sync::Arc;

use vike_errors::{ErrorCode, KeptError};
use vike_marketdata::Symbol;
use vike_model::Venue;
use vike_model::events::{Event, EventKind};
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};

/// What one recent-events line is ([`crate::RecentNoteView::line`]): a delivered event's shape with the figures its
/// line shows, a note the core said itself, or an event salvaged after a handler panicked. One variant per rendering
/// SHAPE (not per event kind), each holding exactly its line's figures by copy, so a line without its twin, or a twin
/// that says another line, is unrepresentable. A reader that needs "every twin of kind K" asks [`Self::kind`], never a
/// pattern on [`Self::Order`]: a fill and a modify are twins of their own shapes.
#[derive(Debug, Clone, PartialEq)]
pub enum RecentLine {
    /// `{kind} {order client id}`: an order's lifecycle line (submitted, accepted, rejected, denied, triggered,
    /// partially filled, filled, canceled, expired, liquidated, cancel rejected, modify rejected), with the error the
    /// event carries (a refusal's, a refused cancel's).
    Order {
        kind: EventKind,
        /// The order's key, said in [`crate::RecentNotes::sessions`].
        order_client_id: OrderIdKey,
        /// The event's error with its words kept by value (`vike_errors::KeptError`): a note stays in the ring, and in
        /// every snapshot a new observer is sent, long after this process's bounded text table may have dropped the
        /// event's own texts. Shared, so a publish's copy of the ring allocates nothing for it.
        error: Option<Arc<KeptError>>,
    },
    /// `FillEvent {order client id} {qty}@{price}`: a fill, its last quantity at its last price.
    Fill { order_client_id: OrderIdKey, qty: f64, price: f64 },
    /// `OrderModified {order client id} qty={new_qty:?} px={new_price:?}`: a modify's new terms, each as the event
    /// stated it (`None` = unchanged).
    Modified { order_client_id: OrderIdKey, new_qty: Option<f64>, new_price: Option<f64> },
    /// `{kind} {symbol}`: a position opened, changed or closed.
    Position { kind: EventKind, symbol: Symbol },
    /// `AccountState {venue}`: a venue's account report.
    Account { venue: Venue },
    /// `{kind} {symbol} {number}`: a funding's amount, a liquidated position's quantity, a commission correction's extra
    /// commission.
    Amount { kind: EventKind, symbol: Symbol, number: f64 },
    /// A line the core wrote itself (a risk watchdog's verdict): what it says, by catalog id and typed params, its
    /// words kept by value as [`Self::Order`]'s `error`. The line itself is the id's word, which the generated catalog
    /// table holds (`vike_errors_table`), not this crate.
    Runtime { says: Arc<KeptError> },
    /// `LOST(panic mid-fold) {line}`: an event's line above, salvaged after a handler panicked mid-fold. Boxed: only a
    /// panic path makes one, so it does not widen every twin.
    Lost(Box<RecentLine>),
}

impl RecentLine {
    /// The twin of `event`'s line: the few figures its line shows, copied off the event, and `error` (the event's own,
    /// `vike_core`'s `error_of`) kept by value on an order's line. No formatting and no heap but for an error.
    /// Exhaustive, no `_` arm: a new `Event` variant is a compile error here, never a line without its twin.
    #[inline]
    #[must_use]
    pub fn of(event: &Event, error: Option<&ErrorCode>) -> RecentLine {
        let order = |order_client_id: OrderIdKey| RecentLine::Order {
            kind: event.kind(),
            order_client_id,
            error: error.map(keep_error),
        };
        match event {
            Event::Fill(e) => RecentLine::Fill {
                order_client_id: e.order_client_id,
                qty: e.last_qty,
                price: e.last_price,
            },
            Event::OrderModified(e) => RecentLine::Modified {
                order_client_id: e.order_client_id,
                new_qty: e.new_qty,
                new_price: e.new_price,
            },
            Event::OrderSubmitted(e) => order(e.order_client_id),
            Event::OrderAccepted(e) => order(e.order_client_id),
            Event::OrderRejected(e) => order(e.order_client_id),
            Event::OrderDenied(e) => order(e.order_client_id),
            Event::OrderTriggered(e) => order(e.order_client_id),
            Event::OrderPartiallyFilled(e) => order(e.order_client_id),
            Event::OrderFilled(e) => order(e.order_client_id),
            Event::OrderCanceled(e) => order(e.order_client_id),
            Event::OrderExpired(e) => order(e.order_client_id),
            Event::OrderLiquidated(e) => order(e.order_client_id),
            Event::OrderCancelRejected(e) => order(e.order_client_id),
            Event::OrderModifyRejected(e) => order(e.order_client_id),
            Event::OrderResized(e) => order(e.order_client_id),
            Event::PositionOpened(e) => {
                RecentLine::Position { kind: event.kind(), symbol: e.symbol }
            }
            Event::PositionChanged(e) => {
                RecentLine::Position { kind: event.kind(), symbol: e.symbol }
            }
            Event::PositionClosed(e) => {
                RecentLine::Position { kind: event.kind(), symbol: e.symbol }
            }
            Event::AccountState(e) => RecentLine::Account { venue: e.venue },
            Event::Funding(e) => {
                RecentLine::Amount { kind: event.kind(), symbol: e.symbol, number: e.amount }
            }
            Event::PositionLiquidated(e) => {
                RecentLine::Amount { kind: event.kind(), symbol: e.symbol, number: e.qty }
            }
            // Its line names no order: a commission correction is the symbol's (its tag is `CommissionCorrectionEvent`).
            Event::CommissionCorrection(e) => RecentLine::Amount {
                kind: event.kind(),
                symbol: e.symbol,
                number: e.extra_commission,
            },
        }
    }

    /// Which event this line is; `None` for a note the core said and for a salvaged event (a lost event decides
    /// nothing: no reader may read a lost `OrderFilled` as a fill).
    #[must_use]
    pub fn kind(&self) -> Option<EventKind> {
        match self {
            RecentLine::Order { kind, .. }
            | RecentLine::Position { kind, .. }
            | RecentLine::Amount { kind, .. } => Some(*kind),
            RecentLine::Fill { .. } => Some(EventKind::Fill),
            RecentLine::Modified { .. } => Some(EventKind::OrderModified),
            RecentLine::Account { .. } => Some(EventKind::AccountState),
            RecentLine::Runtime { .. } | RecentLine::Lost(_) => None,
        }
    }

    /// The order this line names, when it names one (an order's lifecycle line, a fill's, a modify's); `None` for a
    /// position, account or amount line, a note and a salvaged event.
    #[must_use]
    pub fn order_client_id(&self) -> Option<OrderIdKey> {
        match self {
            RecentLine::Order { order_client_id, .. }
            | RecentLine::Fill { order_client_id, .. }
            | RecentLine::Modified { order_client_id, .. } => Some(*order_client_id),
            RecentLine::Position { .. }
            | RecentLine::Account { .. }
            | RecentLine::Amount { .. }
            | RecentLine::Runtime { .. }
            | RecentLine::Lost(_) => None,
        }
    }

    /// **This line's words** ([`RecentLineWords`]), its order named by its key's text under `sessions` (the core's
    /// table). Called ON the core's per-message fold for every delivered event (`vike_core`'s `note_event` says why
    /// the render is not deferred to publish). A [`Self::Runtime`] note writes nothing: its line is its catalog id's
    /// word, which the core writes itself.
    pub fn write_to(&self, out: &mut String, sessions: &dyn OrderSessionsRender) {
        // writing into a `String` cannot fail
        let _ = match self {
            RecentLine::Order { kind, order_client_id, .. } => {
                let (kind, id) = (kind.wire_tag(), sessions.display(*order_client_id));
                RecentLineWords::Named { kind: &kind, name: &id }.write_to(out)
            }
            RecentLine::Fill { order_client_id, qty, price } => {
                let id = sessions.display(*order_client_id);
                RecentLineWords::Fill { id: &id, qty: *qty, price: *price }.write_to(out)
            }
            RecentLine::Modified { order_client_id, new_qty, new_price } => {
                let id = sessions.display(*order_client_id);
                RecentLineWords::Modified { id: &id, new_qty: *new_qty, new_price: *new_price }
                    .write_to(out)
            }
            RecentLine::Position { kind, symbol } => {
                RecentLineWords::Named { kind: &kind.wire_tag(), name: symbol }.write_to(out)
            }
            RecentLine::Account { venue } => {
                let kind = EventKind::AccountState.wire_tag();
                RecentLineWords::Named { kind: &kind, name: venue }.write_to(out)
            }
            RecentLine::Amount { kind, symbol, number } => {
                let kind = kind.wire_tag();
                RecentLineWords::Amount { kind: &kind, name: symbol, number: *number }.write_to(out)
            }
            RecentLine::Runtime { .. } => Ok(()),
            RecentLine::Lost(line) => {
                out.push_str(RecentLineWords::LOST);
                line.write_to(out, sessions);
                Ok(())
            }
        };
    }
}

/// A twin's error with its words read now: the note stays in the ring and every new observer's snapshot long after
/// this process's text table may drop the event's own texts. Off the fold's line: only an order event that carries an
/// error reaches it.
#[cold]
#[inline(never)]
fn keep_error(error: &ErrorCode) -> Arc<KeptError> {
    Arc::new(KeptError::from(*error))
}

/// **THE recent-events line format**: one line's parts, each a [`Display`] its holder supplies, so the core says an
/// order's key through its table (`OrderSessions::display`) and a reader through the frame's, and says a kind, a
/// symbol or a venue by its typed value or by the `vike_model::Named` word a peer wrote. The only place a line's
/// `format!` strings live ([`RecentLine::write_to`] and `vike_tradehub_client::wire::RecentNoteWire::line` both call
/// [`Self::write_to`]).
#[derive(Clone, Copy)]
pub enum RecentLineWords<'a> {
    /// `{kind} {name}`: an order's lifecycle line (its order client id), a position's (its symbol), an account's (its
    /// venue).
    Named { kind: &'a dyn Display, name: &'a dyn Display },
    /// `FillEvent {id} {qty}@{price}`.
    Fill { id: &'a dyn Display, qty: f64, price: f64 },
    /// `OrderModified {id} qty={new_qty:?} px={new_price:?}`: the `Option`s' `Debug` (`Some(2.0)`, `None`).
    Modified { id: &'a dyn Display, new_qty: Option<f64>, new_price: Option<f64> },
    /// `{kind} {name} {number}`.
    Amount { kind: &'a dyn Display, name: &'a dyn Display, number: f64 },
}

impl RecentLineWords<'_> {
    /// What a line salvaged from a handler that panicked mid-fold opens with, before its event's words
    /// ([`RecentLine::Lost`]).
    pub const LOST: &'static str = "LOST(panic mid-fold) ";

    /// Write the line.
    pub fn write_to(&self, out: &mut impl fmt::Write) -> fmt::Result {
        match *self {
            RecentLineWords::Named { kind, name } => write!(out, "{kind} {name}"),
            RecentLineWords::Fill { id, qty, price } => write!(out, "FillEvent {id} {qty}@{price}"),
            RecentLineWords::Modified { id, new_qty, new_price } => {
                write!(out, "OrderModified {id} qty={new_qty:?} px={new_price:?}")
            }
            RecentLineWords::Amount { kind, name, number } => write!(out, "{kind} {name} {number}"),
        }
    }
}
