//! **A paper book's typed answers** (decision 0310): the lifecycle steps an in-process book answers for an order the
//! core numbered, said by that number and the step, with no text. A book built to answer so
//! (`vike_paper::ExecutionClientPaper::answering_typed`) queues a [`BookEvent`] where it queued the `Event` that says
//! the same; the engine folds it through the same fold (`Engine::fold_book`), and where bytes are needed (the bus, a
//! journal, a report) the engine writes the `Event`s the book would have written (`Engine::book_event_as_events`).
//!
//! Which answers are typed: `Submitted` and `Accepted` of a numbered order, and a resting numbered order's fill (its
//! bare fill and its wrap in one answer): every order on the per-order path. Every other answer (a refusal, a cancel, a
//! modify, a trigger, an expiry, a contingency answer, a combo's fills, a HALT refusal) is the `Event` it was, so its
//! rules read the bytes they read.
//!
//! **A history core's drain submit is answered by return** (plan D's C2, decision 0310's amendment of 2026-12-05): its
//! book hands back the last of the `Submitted` and `Accepted` it would have queued (`ExecutionClient::submit_born`), the
//! engine hands that step on (`Engine::submit_order_owned`), and the core folds the two through the same fold where the
//! pump after the submit would have folded them first; [`births_on_this_thread`] counts them in a debug build.

use crate::OrderCoreId;
use vike_marketdata::Symbol;
use vike_model::events::{Event, LiquiditySide};

/// One typed answer: the step `kind` of the order the core numbered `order`, at the book's time `at` (the request's
/// timestamp for a submit's steps, the fill's for a fill: what the `Event` form carries).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BookEvent {
    pub order: OrderCoreId,
    pub at: i64,
    pub kind: BookEventKind,
}

/// The steps a book answers typed (the module doc).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BookEventKind {
    /// `OrderSubmitted`.
    Submitted,
    /// `OrderAccepted`, naming no venue order id (a paper book has no venue).
    Accepted,
    /// A fill of a resting order: the bare `Fill`, then its wrap (`OrderFilled` when `full`, else
    /// `OrderPartiallyFilled`), as the book's two events said it.
    Fill(BookFill),
}

/// A typed fill's facts: every number and name of the book's `FillEvent` but its two texts, which the engine writes
/// from the order's name (`Engine::book_event_as_events`): the trade id is `paper-<order client id>-<n>`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BookFill {
    pub venue: vike_model::Venue,
    pub symbol: Symbol,
    pub side: i32,
    pub last_qty: f64,
    pub last_price: f64,
    pub commission: f64,
    pub commission_asset: Option<vike_model::Asset>,
    pub liquidity_side: LiquiditySide,
    /// The book's fill count this fill took (`ExecutionClientPaper`'s `fill_n`).
    pub n: u64,
    /// Whether it ends the order (`OrderFilled`) or leaves it partly filled (`OrderPartiallyFilled`).
    pub full: bool,
}

impl BookEventKind {
    /// The transition-table step it asks (`vike_model::OrderRecord::take_book_step`, `take_book_fill`).
    pub fn step(self) -> vike_model::LifecycleStep {
        match self {
            BookEventKind::Submitted => vike_model::LifecycleStep::Submitted,
            BookEventKind::Accepted => vike_model::LifecycleStep::Accepted,
            BookEventKind::Fill(f) if f.full => vike_model::LifecycleStep::Filled,
            BookEventKind::Fill(_) => vike_model::LifecycleStep::PartiallyFilled,
        }
    }
}

/// What a client's poll hands the core: an `Event` (with the core's number for its order when the client knows it),
/// or a book's typed answer ([`BookEvent`]).
#[derive(Debug, Clone, PartialEq)]
pub enum Polled {
    Event(Event, Option<OrderCoreId>),
    Book(BookEvent),
}

#[cfg(debug_assertions)]
thread_local! {
    /// How many submits this thread's engines sent answered by return ([`births_on_this_thread`]).
    static BIRTHS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// **How many orders this thread's engines sent BORN** (debug builds only): a submit its book answered by return
/// (the module doc). A test's proof of which verbs are born and which are answered through the pump.
#[cfg(debug_assertions)]
pub fn births_on_this_thread() -> u64 {
    BIRTHS.with(std::cell::Cell::get)
}

/// One more birth on this thread ([`births_on_this_thread`]).
#[cfg(debug_assertions)]
pub(crate) fn note_birth() {
    BIRTHS.with(|births| births.set(births.get() + 1));
}
