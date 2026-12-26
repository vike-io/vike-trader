//! The root page of VENUE-EVENT INGEST: its contract, below, and the types both sides read (`InFlight`, `Born`,
//! `ContingencyDrive`). The code is two files: `crates/vike-core/src/runtime/hot/ingest.rs` (the pump of a backtest's
//! paper books: every order and fill event they answer, folded in place, a quote's paper books, a moment's end and the
//! contingency's one-bit test) and `crates/vike-core/src/runtime/cold/ingest.rs` (the live venue route, the market
//! slot, the journaled and reported pump, the close fills of a `fill = "close"` mount, the contingency book's held
//! work).
//!
//! Venue-event ingest: route an event to its engine, publish it, drain the market slot, pump in-process clients.

use super::*;

/// The own-book event [`CoreThread::fold_own_book_in_place`] is folding: still here when the fold panicked, it goes to
/// the bus's poisoned list, where a publish's drain guard puts the event it was folding. It holds the slot the event
/// is lent in, not the event: nothing is moved into the guard.
pub(in crate::runtime) struct InFlight<'a> {
    pub(in crate::runtime) bus: &'a mut EventBus,
    pub(in crate::runtime) event: &'a mut Option<Event>,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if let Some(event) = self.event.take() {
            self.bus.salvage(event);
        }
    }
}

/// **A submit its book answered by return** (plan D's C2, `vike_execution::ExecutionClient::submit_born`): the order
/// the core numbered, the request's time and the last step the book took (`Submitted` alone for an order it refused,
/// else `Accepted`), as `vike_execution::Engine::submit_order_owned` or, for a PLAIN order, its twin
/// `vike_execution::Engine::submit_order_owned_plain` handed it back ([`CoreThread::fold_born`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Born {
    pub(crate) order: vike_execution::OrderCoreId,
    pub(crate) at: i64,
    pub(crate) last: vike_model::LifecycleStep,
}

impl Born {
    /// Its answers in the book's order: the `Submitted`, then the `Accepted` when the book took the order.
    pub(in crate::runtime) fn answers(self) -> impl Iterator<Item = vike_execution::BookEvent> {
        let answer = move |kind| vike_execution::BookEvent { order: self.order, at: self.at, kind };
        let accepted = self.last == vike_model::LifecycleStep::Accepted;
        std::iter::once(answer(vike_execution::BookEventKind::Submitted))
            .chain(accepted.then(|| answer(vike_execution::BookEventKind::Accepted)))
    }
}

/// What a folded event asks of the contingency book ([`CoreThread::contingency_terminal`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ContingencyDrive {
    /// A fill of `qty` at `px` (the event's own `last_qty`/`last_price`, never the order's cumulative
    /// size); `full` = the order's terminal `OrderFilled`.
    Fill { qty: f64, price: f64, full: bool },
    /// The order ended (cancelled, rejected, denied, expired); what it filled before is read at the drive.
    Ended,
}

#[cfg(test)]
#[path = "tests/own_book_in_place.rs"]
mod own_book_in_place_tests;
