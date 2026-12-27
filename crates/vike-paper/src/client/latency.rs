//! **The order latency on a paper book** ([`ExecutionClientPaper::with_latency_model`]; `[exchange]
//! order_latency_ms` / `fill_latency_ms`): the simulator's tick-lane law, on the SAME in-flight queue
//! (`vike_fills::latency::LatencyGate`, its `submit` and `drain_due`), never a second one. The simulator's glue is
//! `crates/vike-simulator/src/engine/delivery.rs`; this is the book's.
//!
//! - **The entry leg.** What the strategy sends on the QUOTE clock (a quote judged the book since its last own bar,
//!   `ExecutionClientPaper::quoted`) reaches the book `entry()` after it was sent, at the book's clock (the standing
//!   quote's time, or the request's when later): a new order is accepted at once as ever (its refusals, its
//!   `Accepted`, its links and deadline) and RESTS only when it lands; a cancel and a modify take effect only when they
//!   land, judged at their sending (HALT, a trigger modify's refusal) and answered when they land. The gate lands
//!   every action due at the first market event (a quote, or a bar of the book) stamped at or after it, BEFORE that
//!   event judges anything, so an order sent `entry()` ago meets it and a cancel sent too recently cannot save its
//!   order (`deliver_due_orders`). An order in flight meets no standing quote at its submit. A negative entry (a
//!   recorded rejection) lands nothing: the order ends `OrderCanceled` (`Refused`), a cancel answers
//!   `OrderCancelRejected` and a modify `OrderModifyRejected`, each in `RefusalOrderDenial::LatencyReject`'s words (the
//!   simulator's `"latency_reject"` drop).
//! - **The response leg covers what the simulator's covers, exactly** (`vike_fills::latency`'s "WHAT THE RESPONSE LEG
//!   COVERS"): the book's own state (its position, its resting orders) moves at the match; what the core HEARS of a
//!   fill made on a quote (its fill events, and any later event of that order, its end among them) is held until
//!   `fill time + response()` and handed over at the first market event at or after it, before the fills that event
//!   makes (`deliver_due_fills`): the engine's position, and so a strategy's `position()`, moves then, as the
//!   simulator's shadow position does. Every fill of a quote is held, a response of 0 included (heard at the next
//!   event, the simulator's one-tick drain).
//! - **The bar clock never consults the gate**, as the simulator's bar lane does not (`run_ticks` alone arms it): an
//!   action sent on a bar, and a fill made on one, are as without the model. A fill at a close or an open is the bar
//!   clock's too.
//!
//! ⚠ Not modelled (the simulator models none either): a combo (the gate never holds one), a time-in-force deadline
//! of an order still in flight (it is forgotten if it passes before the order lands), and the post-only check, which
//! stays at the submit.

use vike_execution::{BookEvent, BookEventKind, OrderCoreId, Polled};
use vike_fills::latency::{
    LatencyGate, LatencyModelInFlightAction, LatencyModelKind, LatencyOrder,
};
use vike_model::events::{
    CancelCause, Event, OrderCancelRejected, OrderFilled, OrderModifyRejected, OrderPartiallyFilled,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderRequest, RefusalOrderDenial};

use super::ExecutionClientPaper;
use crate::refusals::refusal_error;

/// What an action the gate holds names (`PaperLatency::sent`).
enum Sent {
    /// A new order: its key (`OrderResting::qid`), its id and the core's number of it, which `ids` takes when it lands.
    Order(u64, OrderIdKey, Option<OrderCoreId>),
    /// A cancel of the order named so, and the cause it was sent for.
    Cancel(OrderIdKey, Option<OrderCoreId>, CancelCause),
    /// A modify: the request it was sent with and the core's number of its order.
    Modify(Box<OrderRequest>, Option<OrderCoreId>),
}

/// The latency gate of one paper book (the module doc).
pub(super) struct PaperLatency {
    gate: LatencyGate,
    /// What each held action names, by its sequence (`vike_fills::latency::LatencyModelInFlight::sequence`).
    sent: Vec<(u64, Sent)>,
    /// The response leg: each answer held, with the instant (epoch ns) the core may hear it, in the order it was made.
    heard: Vec<(i64, Polled)>,
}

impl PaperLatency {
    pub(super) fn new(model: &LatencyModelKind) -> Self {
        // a paper book is one symbol: no venue-hold table (the simulator's is empty without a properties source)
        PaperLatency {
            gate: LatencyGate::with_holds(model, Vec::new()),
            sent: Vec::new(),
            heard: Vec::new(),
        }
    }

    /// Hold `action`, sent at `now_ms`, naming `sent`: `false` for a recorded rejection (nothing held).
    fn send(
        &mut self,
        now_ms: i64,
        desc: &LatencyOrder,
        action: LatencyModelInFlightAction,
        sent: Sent,
    ) -> bool {
        if !self.gate.submit(now_ms, desc, action) {
            return false;
        }
        let sequence = self.gate.queue.last().map_or(0, |f| f.sequence);
        self.sent.push((sequence, sent));
        true
    }

    fn take_sent(&mut self, sequence: u64) -> Option<Sent> {
        let at = self.sent.iter().position(|(s, _)| *s == sequence)?;
        Some(self.sent.swap_remove(at).1)
    }
}

/// The fill an answer carries: its time and the descriptor the response leg is asked with.
fn fill_of(polled: &Polled) -> Option<(i64, LatencyOrder)> {
    let desc = |side, qty, price| LatencyOrder::new(side, qty, Some(price));
    match polled {
        Polled::Book(BookEvent { at, kind: BookEventKind::Fill(f), .. }) => {
            Some((*at, desc(f.side, f.last_qty, f.last_price)))
        }
        Polled::Event(
            Event::Fill(f)
            | Event::OrderFilled(OrderFilled { fill: f, .. })
            | Event::OrderPartiallyFilled(OrderPartiallyFilled { fill: f, .. }),
            _,
        ) => Some((f.timestamp, desc(f.side, f.last_qty, f.last_price))),
        _ => None,
    }
}

/// The order an answer names: the core's number of it, else its id where the answer states one.
// shortcut: an un-numbered answer names its order here only when it is a fill or a cancel; upgrade if another kind
// of answer must wait behind a held fill of a book no core numbers.
fn order_of(polled: &Polled) -> (Option<OrderCoreId>, Option<OrderIdKey>) {
    match polled {
        Polled::Book(b) => (Some(b.order), None),
        Polled::Event(event, number) => {
            let id = match event {
                Event::Fill(f) => Some(f.order_client_id),
                Event::OrderFilled(x) => Some(x.order_client_id),
                Event::OrderPartiallyFilled(x) => Some(x.order_client_id),
                Event::OrderCanceled(x) => Some(x.order_client_id),
                _ => None,
            };
            (*number, id)
        }
    }
}

/// Whether two answers' orders, as [`order_of`] reads them, are one.
fn same_order(
    a: (Option<OrderCoreId>, Option<OrderIdKey>),
    b: (Option<OrderCoreId>, Option<OrderIdKey>),
) -> bool {
    match (a, b) {
        ((Some(x), _), (Some(y), _)) => x == y,
        ((_, Some(x)), (_, Some(y))) => x == y,
        _ => false,
    }
}

impl ExecutionClientPaper {
    fn latency_mut(&mut self) -> Option<&mut PaperLatency> {
        self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.latency.as_deref_mut())
    }

    /// Whether the gate holds what is sent now: armed, and the book on the quote clock (the module doc).
    fn gates_now(&self) -> bool {
        self.quoted()
            && !self.held_for_close
            && self.terms.as_ref().is_some_and(|t| t.latency.is_some())
    }

    /// The book's clock as something is sent: the standing quote's time, or `at` when later.
    fn sent_at(&self, at: i64) -> i64 {
        self.quote.map_or(at, |q| q.2.max(at))
    }

    /// The key of an order in flight `matches` names.
    pub(super) fn flying_key(
        &self,
        matches: impl Fn(&(u64, OrderIdKey, Option<OrderCoreId>)) -> bool,
    ) -> Option<u64> {
        let latency = self.terms.as_ref()?.latency.as_ref()?;
        latency.sent.iter().find_map(|(_, sent)| match *sent {
            Sent::Order(qid, id, number) if matches(&(qid, id, number)) => Some(qid),
            _ => None,
        })
    }

    /// The order `key` that `request` just rested, taken back out of the book and handed to the gate when the gate
    /// holds what is sent now (`terms_submitted`): `true` then. It is the last order `pending` and `ids` hold.
    pub(super) fn hold_order(&mut self, key: u64, request: &OrderRequest) -> bool {
        if !self.gates_now() || self.pending.last().is_none_or(|o| o.qid != key) {
            return false;
        }
        let now = self.sent_at(request.timestamp);
        let Some(order) = self.pending.edit(&mut self.busy).pop() else { return false };
        let (_, id, number, _) =
            self.ids.pop().unwrap_or((key, request.order_client_id, None, i64::MIN));
        if !self.post_only_at_release.is_empty() {
            self.post_only_at_release.edit(&mut self.busy).retain(|k| *k != key);
        }
        let desc = LatencyOrder::new(order.side, order.size, order.price);
        let action = LatencyModelInFlightAction::Push { si: 0, order };
        let sent = Sent::Order(key, id, number);
        let held = self.latency_mut().is_some_and(|l| l.send(now, &desc, action, sent));
        if !held {
            let error = refusal_error(&RefusalOrderDenial::LatencyReject);
            self.retire_as((key, number), id, (CancelCause::Refused, error), now);
        }
        true
    }

    /// A cancel of the order `name` (numbered `number`), sent for `cause`, handed to the gate when it holds what is
    /// sent now and the order rests or flies (a combo's is never held): `true` then.
    #[cold]
    #[inline(never)]
    pub(super) fn hold_cancel(
        &mut self,
        name: OrderIdKey,
        number: Option<OrderCoreId>,
        cause: CancelCause,
    ) -> bool {
        if !self.gates_now() {
            return false;
        }
        let Some(qid) = self.key_named(name, number) else { return false };
        let now = self.sent_at(i64::MIN);
        let action = LatencyModelInFlightAction::CancelQueueId { si: 0, qid };
        let sent = Sent::Cancel(name, number, cause);
        if !self.latency_mut().is_some_and(|l| l.send(now, &LatencyOrder::NONE, action, sent)) {
            let error = refusal_error(&RefusalOrderDenial::LatencyReject);
            let refused = Event::OrderCancelRejected(OrderCancelRejected {
                order_client_id: name,
                timestamp: now,
                error,
            });
            self.emit_as(refused, number);
        }
        true
    }

    /// A modify `request` sends (`new_qty`, `new_price`, a trigger modify's `new_trigger`) handed to the gate when it
    /// holds what is sent now, HALT does not refuse it now, and its order rests or flies: `true` then.
    #[cold]
    #[inline(never)]
    pub(super) fn hold_modify(
        &mut self,
        request: &OrderRequest,
        number: Option<OrderCoreId>,
        (new_qty, new_price, new_trigger): (Option<f64>, Option<f64>, Option<f64>),
    ) -> bool {
        if !self.gates_now() || self.halt_engaged() {
            return false;
        }
        let Some(qid) = self.key_named(request.order_client_id, number) else { return false };
        let now = self.sent_at(request.timestamp);
        let desc = LatencyOrder::new(0, new_qty.unwrap_or(0.0), new_price);
        let action = LatencyModelInFlightAction::ModifyQueueId {
            si: 0,
            qid,
            new_qty,
            new_price,
            new_trigger,
        };
        let sent = Sent::Modify(Box::new(request.clone()), number);
        if !self.latency_mut().is_some_and(|l| l.send(now, &desc, action, sent)) {
            let refused = Event::OrderModifyRejected(OrderModifyRejected {
                order_client_id: request.order_client_id,
                timestamp: now,
                denial: None,
                error: refusal_error(&RefusalOrderDenial::LatencyReject),
            });
            self.emit_as(refused, number);
        }
        true
    }

    /// At a market event stamped `ts`: the held answers now due go to the core, then every action now due lands, in
    /// the gate's order (`drain_due`). Nothing without the model.
    pub(super) fn deliver_due(&mut self, ts: i64) {
        let Some(latency) = self.latency_mut() else { return };
        let now_ns = ts.saturating_mul(1_000_000);
        let (due, held): (Vec<_>, Vec<_>) = std::mem::take(&mut latency.heard)
            .into_iter()
            .partition(|(visible, _)| *visible <= now_ns);
        latency.heard = held;
        let due = due.into_iter().map(|(_, polled)| polled);
        let landing =
            if latency.gate.in_flight_len() == 0 { Vec::new() } else { latency.gate.drain_due(ts) };
        let mut sent = Vec::with_capacity(landing.len());
        for f in landing {
            sent.push((latency.take_sent(f.sequence), f.action));
        }
        self.events.extend(due);
        for (named, action) in sent {
            self.land(action, named);
        }
    }

    /// One held action reaching the book.
    fn land(&mut self, action: LatencyModelInFlightAction, named: Option<Sent>) {
        match (action, named) {
            (
                LatencyModelInFlightAction::Push { order, .. },
                Some(Sent::Order(qid, id, number)),
            ) => {
                // a held OTO exit stays held: `refresh_held` dropped it while it flew
                if self.contingency.is_held(id) && !self.held.contains(&qid) {
                    self.held.push(qid);
                }
                self.rest_again(order, id, number);
            }
            (
                LatencyModelInFlightAction::CancelQueueId { qid, .. },
                Some(Sent::Cancel(name, number, cause)),
            ) => {
                // gone already (filled, or still in flight under a later action): nothing to say, as the simulator's
                // `cancel_queue_id` finds nothing
                let rested = self.unrest_key(qid);
                self.end_canceled(name, rested.is_some(), rested.flatten().or(number), cause);
            }
            (
                LatencyModelInFlightAction::ModifyQueueId {
                    new_qty, new_price, new_trigger, ..
                },
                Some(Sent::Modify(request, number)),
            ) => match new_trigger {
                None => self.modify_now(&request, number, new_qty, new_price),
                // shortcut: a trigger modify its order outgrew in flight (a stop-limit fired to its `Limit`) is
                // dropped unanswered; upgrade by answering `OrderModifyRejected` once the engine's words are typed.
                Some(trigger) => {
                    let _ = self.modify_trigger_now(&request, number, new_qty, new_price, trigger);
                }
            },
            _ => debug_assert!(false, "an action the gate held without its names"),
        }
    }

    /// The response leg (the module doc): every answer from `from` on that carries a fill, and every later one of an
    /// order with a fill held, is held until the core may hear it. Nothing without the model.
    pub(super) fn hold_heard(&mut self, from: usize) {
        if self.events.len() <= from || self.terms.as_ref().is_none_or(|t| t.latency.is_none()) {
            return;
        }
        let made: Vec<Polled> = self.events.drain(from..).collect();
        let Some(latency) =
            self.terms.edit(&mut self.busy).as_mut().and_then(|t| t.latency.as_deref_mut())
        else {
            return;
        };
        let mut kept = Vec::new();
        for polled in made {
            let order = order_of(&polled);
            let visible = match fill_of(&polled) {
                Some((at, desc)) => Some(
                    at.saturating_mul(1_000_000)
                        .saturating_add(latency.gate.response_ns(at, &desc)),
                ),
                None => latency
                    .heard
                    .iter()
                    .rev()
                    .find(|(_, p)| same_order(order_of(p), order))
                    .map(|h| h.0),
            };
            match visible {
                Some(visible) => latency.heard.push((visible, polled)),
                None => kept.push(polled),
            }
        }
        self.events.extend(kept);
    }
}
