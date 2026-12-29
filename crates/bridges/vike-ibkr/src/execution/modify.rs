//! Modifies in flight on the socket backend, and the three ways one ends.
//!
//! TWS has no modify verb: an order is modified by PLACING IT AGAIN under its own `orderId`, and the
//! venue answers with an `openOrder` row carrying the terms it now holds (there is no "modified"
//! status). So the bridge cannot know a modify worked from the write alone, and it must not claim
//! one did. A request is therefore kept here from the moment it is written until the venue says
//! something about it:
//!
//! * **confirmed**: an `openOrder` row of this order whose terms are the requested ones (or any other
//!   terms than the ones it had: the venue's are the truth, and they are what `OrderModified`
//!   carries). A row that still shows the OLD terms is an unrelated update (a status change, a
//!   partial fill) that crossed the request on the wire, and confirms nothing;
//! * **refused**: an order-rejection-class error naming the order while the request is pending. It
//!   refuses the MODIFY: the order keeps working at its old terms, so it must not reach
//!   [`crate::execution::event_mapper::EventMapper::on_error`]'s terminal;
//! * **unconfirmed**: nothing came within [`MODIFY_CONFIRM_WAIT_MS`]. `OrderModifyRejected` says so, and
//!   says the order may nevertheless have been modified (a refusal TWS sent with no order id cannot be
//!   attributed to the request).
//!
//! One modify per order is in flight at a time: a second is refused (non-terminal, not sent) until the first is
//! answered, because the engine's view of the order lags the venue's and two open requests cannot be told
//! apart by their echoes ([`PendingModifies::note`]).
//!
//! Clockless like the mapper that holds it: [`PendingModifies::sweep`] takes `now_ms` and stamps a request
//! at the first sweep that sees it, so the effective wait is the bound to within one sweep interval.
//!
//! By KEY (plan D's N5″-4): a request is kept under its order's [`OrderIdKey`] in the host's session table, and every
//! answer names its order by that key (N5″-5); the table renders it for a log line only.

use std::sync::Arc;

use vike_bridge_core::rest::{modify_answer_time, modify_refused};
use vike_execution::OrderKeyIndex;
use vike_model::RefusalOrderId;
use vike_model::events::{Event, OrderModified};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

use crate::execution::event_mapper::IbkrOpenOrder;
use crate::refusals::RefusalIbkrOrder;

/// How long a modify may wait for the venue's echo before it is reported unconfirmed.
pub(crate) const MODIFY_CONFIRM_WAIT_MS: i64 = 10_000;

/// Prices and quantities from TWS are decimal strings parsed to `f64`, and the request's own came from
/// the same grid, so an exact compare would do; this absorbs a last-digit difference all the same. The cpapi backend's
/// read back of a modify compares the order list's terms with it too.
pub(crate) fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

fn same_price(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// One modify written to the venue and not yet answered.
#[derive(Clone, Debug)]
pub(crate) struct PendingModify {
    pub(crate) order_id: i32,
    /// The order's total quantity and price (the trigger for a stop) BEFORE the request.
    pub(crate) before_qty: f64,
    pub(crate) before_price: Option<f64>,
    /// The same two, as requested.
    pub(crate) new_qty: f64,
    pub(crate) new_price: Option<f64>,
    /// The price is a stop's trigger (TWS `auxPrice`), not a limit price.
    pub(crate) is_stop: bool,
    /// A TRIGGER modify of a stop-limit or a take-profit (`ExecutionClient::modify_trigger`): its trigger (TWS
    /// `auxPrice`) before and as requested, matched on the echo beside the price ([`PendingModify::with_trigger`]).
    /// `None` for every other modify, which leaves the trigger alone and is matched exactly as before.
    pub(crate) trigger: Option<(Option<f64>, f64)>,
    /// Stamped by the first sweep that sees the request (see the module doc).
    first_seen_ms: Option<i64>,
}

impl PendingModify {
    pub(crate) fn new(
        order_id: i32,
        before: (f64, Option<f64>),
        requested: (f64, Option<f64>),
        is_stop: bool,
    ) -> Self {
        Self {
            order_id,
            before_qty: before.0,
            before_price: before.1,
            new_qty: requested.0,
            new_price: requested.1,
            is_stop,
            trigger: None,
            first_seen_ms: None,
        }
    }

    /// The request also moves the trigger, from `before` to `new`.
    #[must_use]
    pub(crate) fn with_trigger(mut self, before: Option<f64>, new: f64) -> Self {
        self.trigger = Some((before, new));
        self
    }
}

/// The modifies in flight, by order key.
#[derive(Default)]
pub(crate) struct PendingModifies {
    by_key: OrderKeyIndex<PendingModify>,
    /// The terms (quantity, price) the venue last CONFIRMED for an order of ours. The engine's own view of the
    /// order lags the venue's by the event hop, so the "before" of the next modify is taken from here when known:
    /// a request stamped with stale terms would take a late row of the previous terms for proof of itself. The third
    /// term is the trigger an echo showed (`auxPrice`), `None` when no echo said it.
    confirmed: OrderKeyIndex<(f64, Option<f64>, Option<f64>)>,
    /// The table the keys are of, which renders an order's id in a log line (the mapper's).
    sessions: Arc<OrderSessions>,
}

fn modified(
    order_client_id: OrderIdKey,
    order_id: i32,
    qty: f64,
    price: Option<f64>,
    trigger: Option<f64>,
) -> Event {
    Event::OrderModified(OrderModified {
        order_client_id,
        venue_order_id: Some(order_id.to_string().into()),
        new_qty: Some(qty),
        new_price: price,
        new_trigger_price: trigger,
        // TWS's order rows state no time: the moment the answer was received
        timestamp: vike_bridge_core::rest::modify_answer_time(None),
    })
}

/// The modify's non-terminal refusal, stamped when it was received (TWS's order rows state no time).
fn rejected(order_client_id: OrderIdKey, why: RefusalIbkrOrder, refusal: RefusalOrderId) -> Event {
    modify_refused(order_client_id, refusal, why, modify_answer_time(None))
}

impl PendingModifies {
    /// No modify in flight, the answers rendered in `sessions`.
    pub(crate) fn new(sessions: Arc<OrderSessions>) -> Self {
        Self { by_key: OrderKeyIndex::default(), confirmed: OrderKeyIndex::default(), sessions }
    }

    /// Keep a request that is about to be written, or REFUSE it (`Some(advisory)`, nothing kept, and the caller
    /// must not write it) while an earlier modify of the same order is still unanswered.
    ///
    /// One request in flight per order is the whole design: with two open, the engine still shows the OLD terms
    /// when the second is built, so the first one's echo matches neither "asked" nor "before" of the second and
    /// would be taken for proof of it, and the true echo of the second would then find nothing waiting. A
    /// refused modify costs the operator one retry once the first is answered (at most
    /// [`MODIFY_CONFIRM_WAIT_MS`]); a wrong `OrderModified` costs the engine's idea of the order's terms.
    pub(crate) fn note(&mut self, key: OrderIdKey, mut pending: PendingModify) -> Option<Event> {
        if self.by_key.contains_key(key) {
            return Some(rejected(
                key,
                RefusalIbkrOrder::ModifyStillWaiting,
                RefusalOrderId::ModifyRefused,
            ));
        }
        if let Some(&(qty, price, trigger)) = self.confirmed.get(key) {
            pending.before_qty = qty;
            pending.before_price = price;
            if let (Some((before, _)), Some(t)) = (pending.trigger.as_mut(), trigger) {
                *before = Some(t);
            }
        }
        self.by_key.insert(key, pending);
        None
    }

    /// The venue vouched for the modify of `key`'s order without an echo (a backend that answers synchronously): its
    /// terms are the last confirmed ones (its trigger is not said, so the next trigger modify's "before" is the
    /// engine's).
    pub(crate) fn record_confirmed(&mut self, key: OrderIdKey, qty: f64, price: Option<f64>) {
        self.confirmed.insert(key, (qty, price, None));
    }

    /// The only order with a modify in flight, when exactly one is: an id-less order-rejection notice that
    /// arrives with nothing else it could belong to is that modify's.
    pub(crate) fn sole_open(&self) -> Option<OrderIdKey> {
        let mut it = self.by_key.keys();
        match (it.next(), it.next()) {
            (Some(key), None) => Some(key),
            _ => None,
        }
    }

    /// Whether any modify is in flight.
    pub(crate) fn any_open(&self) -> bool {
        !self.by_key.is_empty()
    }

    /// An id-less order-rejection notice attributed to the modify of `key`'s order (see [`PendingModifies::sole_open`]):
    /// refuses that modify, saying the attribution is a guess.
    pub(crate) fn refuse_unattributed(&mut self, key: OrderIdKey, msg: &str) -> Option<Event> {
        self.by_key.remove(key)?;
        Some(rejected(
            key,
            RefusalIbkrOrder::ModifyRefusalUnattributed { words: msg.to_string() },
            RefusalOrderId::VenueRefused,
        ))
    }

    /// Take the request of `key`'s order out (the write failed, or the backend vouched for it synchronously).
    pub(crate) fn take(&mut self, key: OrderIdKey) -> Option<PendingModify> {
        self.by_key.remove(key)
    }

    /// The order ended: a modify of it is moot, and nothing is owed (the engine ignores an advisory for a
    /// finished order).
    pub(crate) fn forget(&mut self, key: OrderIdKey) {
        self.confirmed.remove(key);
        if self.by_key.remove(key).is_some() {
            tracing::debug!(
                order_client_id = %self.sessions.display(key),
                "ibkr: a modify was pending when its order ended; dropped"
            );
        }
    }

    /// Whether a modify of this IB order id is in flight.
    #[cfg(test)]
    pub(crate) fn has_order(&self, order_id: i32) -> bool {
        self.by_key.iter().any(|(_, p)| p.order_id == order_id)
    }

    /// An order-rejection-class error named `order_id` while its modify was in flight: it refuses the modify,
    /// not the order. `None` = no modify of that order is pending.
    pub(crate) fn refuse_for_order(&mut self, order_id: i32, msg: &str) -> Option<Event> {
        let key =
            self.by_key.iter().find_map(|(key, p)| (p.order_id == order_id).then_some(key))?;
        self.by_key.remove(key);
        Some(rejected(
            key,
            RefusalIbkrOrder::ModifyRefusedByTws { words: msg.to_string() },
            RefusalOrderId::VenueRefused,
        ))
    }

    /// One `openOrder` row of THIS client's order `key`: it confirms the pending modify of that order, if
    /// there is one and the row speaks for the new terms (see the module doc).
    pub(crate) fn on_row(&mut self, key: OrderIdKey, row: &IbkrOpenOrder) -> Option<Event> {
        let p = self.by_key.get(key)?;
        if p.order_id != row.order_id {
            return None;
        }
        let row_price = if p.is_stop { row.aux_price } else { row.limit_price };
        // A trigger modify is matched on the trigger too; any other modify reads no trigger, as before.
        let (trigger_asked, trigger_unchanged) = p.trigger.map_or((true, true), |(before, new)| {
            (same_price(row.aux_price, Some(new)), same_price(row.aux_price, before))
        });
        let asked =
            same(row.total_qty, p.new_qty) && same_price(row_price, p.new_price) && trigger_asked;
        let unchanged = same(row.total_qty, p.before_qty)
            && same_price(row_price, p.before_price)
            && trigger_unchanged;
        if !asked && unchanged {
            return None; // a row from before the modify took effect
        }
        let (order_id, qty) = (p.order_id, row.total_qty);
        let price = row_price.or(p.new_price);
        let trigger = p.trigger.map(|(_, new)| row.aux_price.unwrap_or(new));
        // The event carries the venue's terms: the trigger only for a trigger modify, as the echo shows it.
        let reported_trigger = p.trigger.and(row.aux_price);
        self.by_key.remove(key);
        self.confirmed.insert(key, (qty, price, trigger.or(row.aux_price)));
        Some(modified(key, order_id, qty, row_price, reported_trigger))
    }

    /// Close every request that has waited `wait_ms` for an echo that did not come.
    pub(crate) fn sweep(&mut self, now_ms: i64, wait_ms: i64) -> Vec<Event> {
        let mut out = Vec::new();
        let keys: Vec<OrderIdKey> = self.by_key.keys().collect();
        for key in keys {
            let Some(p) = self.by_key.get_mut(key) else { continue };
            let since = *p.first_seen_ms.get_or_insert(now_ms);
            if now_ms - since < wait_ms {
                continue;
            }
            self.by_key.remove(key);
            let event = rejected(
                key,
                RefusalIbkrOrder::ModifyUnconfirmed { wait_s: wait_ms / 1000 },
                RefusalOrderId::OutcomeUnknown,
            );
            out.push(event);
        }
        out
    }

    /// How many modifies are in flight.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.by_key.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_order_sessions::test_support::key;

    fn row(order_id: i32, qty: f64, limit: Option<f64>, aux: Option<f64>) -> IbkrOpenOrder {
        IbkrOpenOrder {
            order_id,
            order_ref: "c1".into(),
            total_qty: qty,
            status: "Submitted".into(),
            limit_price: limit,
            aux_price: aux,
            ..Default::default()
        }
    }

    /// A limit order at 100 for 10, asked to go to 101 for 12.
    fn pending_limit() -> PendingModify {
        PendingModify::new(105, (10.0, Some(100.0)), (12.0, Some(101.0)), false)
    }

    #[test]
    fn the_venue_row_with_the_new_terms_confirms_and_closes_the_request() {
        let mut p = PendingModifies::default();
        assert!(p.note(key("c1"), pending_limit()).is_none());
        let event = p.on_row(key("c1"), &row(105, 12.0, Some(101.0), None)).expect("confirmed");
        match event {
            Event::OrderModified(m) => {
                assert_eq!(m.order_client_id, key("c1"));
                assert_eq!(m.venue_order_id.as_ref().map(|v| v.as_str()), Some("105"));
                assert_eq!(m.new_qty, Some(12.0));
                assert_eq!(m.new_price, Some(101.0));
            }
            other => panic!("expected OrderModified, got {other:?}"),
        }
        assert_eq!(p.len(), 0, "a confirmed request is closed");
        assert!(p.on_row(key("c1"), &row(105, 12.0, Some(101.0), None)).is_none(), "once");
    }

    /// An `openOrder` that crossed the request on the wire still shows the OLD terms: it confirms nothing.
    #[test]
    fn a_row_still_showing_the_old_terms_confirms_nothing() {
        let mut p = PendingModifies::default();
        p.note(key("c1"), pending_limit());
        assert!(p.on_row(key("c1"), &row(105, 10.0, Some(100.0), None)).is_none());
        assert_eq!(p.len(), 1, "the request is still waiting");
    }

    /// TWS holding other terms than asked (it snapped the price to a tick, say) are the truth, and are what
    /// `OrderModified` carries.
    #[test]
    fn terms_the_venue_adjusted_are_reported_as_the_venue_holds_them() {
        let mut p = PendingModifies::default();
        p.note(key("c1"), pending_limit());
        match p.on_row(key("c1"), &row(105, 12.0, Some(100.95), None)) {
            Some(Event::OrderModified(m)) => assert_eq!(m.new_price, Some(100.95)),
            other => panic!("expected OrderModified, got {other:?}"),
        }
    }

    #[test]
    fn a_stop_is_confirmed_on_its_aux_price_not_its_limit_price() {
        let mut p = PendingModifies::default();
        p.note(key("c1"), PendingModify::new(105, (10.0, Some(180.0)), (10.0, Some(182.0)), true));
        assert!(p.on_row(key("c1"), &row(105, 10.0, None, Some(180.0))).is_none(), "old trigger");
        match p.on_row(key("c1"), &row(105, 10.0, None, Some(182.0))) {
            Some(Event::OrderModified(m)) => assert_eq!(m.new_price, Some(182.0)),
            other => panic!("expected OrderModified, got {other:?}"),
        }
    }

    /// A TRIGGER modify (a limit-if-touched at limit 201 / trigger 200, asked to trigger at 205 with the limit kept) is
    /// confirmed only by a row showing the new trigger as `auxPrice`, and `OrderModified` carries it; a row that still
    /// shows the old trigger confirms nothing. A plain modify says nothing of a trigger, as before.
    #[test]
    fn a_trigger_modify_is_confirmed_on_its_aux_price_and_reports_the_trigger() {
        let mut p = PendingModifies::default();
        let pending = PendingModify::new(105, (10.0, Some(201.0)), (10.0, Some(201.0)), false)
            .with_trigger(Some(200.0), 205.0);
        assert!(p.note(key("c1"), pending).is_none());
        assert!(
            p.on_row(key("c1"), &row(105, 10.0, Some(201.0), Some(200.0))).is_none(),
            "old trigger"
        );
        match p.on_row(key("c1"), &row(105, 10.0, Some(201.0), Some(205.0))) {
            Some(Event::OrderModified(m)) => {
                assert_eq!((m.new_price, m.new_trigger_price), (Some(201.0), Some(205.0)))
            }
            other => panic!("expected OrderModified, got {other:?}"),
        }
        // The next trigger modify takes its "before" trigger from that echo, not from a stale engine view: a late row
        // of the first modify's terms proves nothing of the second.
        let second = PendingModify::new(105, (10.0, Some(201.0)), (10.0, Some(201.0)), false)
            .with_trigger(Some(200.0), 206.0);
        assert!(p.note(key("c1"), second).is_none());
        assert!(p.on_row(key("c1"), &row(105, 10.0, Some(201.0), Some(205.0))).is_none());
        assert!(matches!(
            p.on_row(key("c1"), &row(105, 10.0, Some(201.0), Some(206.0))),
            Some(Event::OrderModified(m)) if m.new_trigger_price == Some(206.0)
        ));

        p.note(key("c2"), pending_limit());
        match p.on_row(key("c2"), &row(105, 12.0, Some(101.0), Some(99.0))) {
            Some(Event::OrderModified(m)) => {
                assert_eq!(m.new_trigger_price, None, "a plain modify")
            }
            other => panic!("expected OrderModified, got {other:?}"),
        }
    }

    #[test]
    fn a_row_of_another_order_or_without_a_request_is_ignored() {
        let mut p = PendingModifies::default();
        assert!(p.on_row(key("c1"), &row(105, 12.0, Some(101.0), None)).is_none(), "no request");
        p.note(key("c1"), pending_limit());
        assert!(p.on_row(key("c1"), &row(999, 12.0, Some(101.0), None)).is_none(), "another id");
        assert!(
            p.on_row(key("c2"), &row(105, 12.0, Some(101.0), None)).is_none(),
            "another order client id"
        );
    }

    #[test]
    fn an_unanswered_request_is_reported_unconfirmed_after_the_bound_and_not_before() {
        let mut p = PendingModifies::default();
        p.note(key("c1"), pending_limit());
        assert!(p.sweep(0, 10_000).is_empty(), "the first sweep only stamps it");
        assert!(p.sweep(9_999, 10_000).is_empty());
        let evs: Vec<Event> = p.sweep(10_000, 10_000);
        match evs.as_slice() {
            [Event::OrderModifyRejected(r)] => {
                assert_eq!(r.order_client_id, key("c1"));
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    RefusalIbkrOrder::ModifyUnconfirmed { wait_s: 10 }.checked_error(),
                    "outcome unknown: {r:?}"
                );
            }
            other => panic!("expected one OrderModifyRejected, got {other:?}"),
        }
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn a_second_modify_is_refused_while_the_first_is_unanswered_and_the_first_stays_valid() {
        let mut p = PendingModifies::default();
        assert!(p.note(key("c1"), pending_limit()).is_none());
        let second = PendingModify::new(105, (10.0, Some(100.0)), (10.0, Some(102.0)), false);
        match p.note(key("c1"), second) {
            Some(Event::OrderModifyRejected(r)) => {
                assert_eq!(r.order_client_id, key("c1"));
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    RefusalIbkrOrder::ModifyStillWaiting.checked_error(),
                    "the modify refused, NOT sent: {r:?}"
                );
            }
            other => panic!("expected the refusal of the second modify, got {other:?}"),
        }
        assert_eq!(p.len(), 1, "only the first is kept");
        // The first one's echo (the only one the venue will send) confirms the FIRST request, with its terms.
        match p.on_row(key("c1"), &row(105, 12.0, Some(101.0), None)) {
            Some(Event::OrderModified(m)) => {
                assert_eq!(m.new_qty, Some(12.0));
                assert_eq!(m.new_price, Some(101.0));
            }
            other => panic!("expected OrderModified of the first modify, got {other:?}"),
        }
        assert_eq!(p.len(), 0);
    }

    /// Once the first is answered the next modify is accepted again, and its "before" is the terms the venue
    /// last CONFIRMED even when the engine's snapshot still showed the original ones (the event hop): so a
    /// late row of the first modify's terms confirms nothing of the second.
    #[test]
    fn the_next_modify_takes_its_before_from_the_last_confirmed_terms() {
        let mut p = PendingModifies::default();
        assert!(p.note(key("c1"), pending_limit()).is_none());
        assert!(p.on_row(key("c1"), &row(105, 12.0, Some(101.0), None)).is_some());
        // Built from the engine's stale snapshot (10 @ 100) although the venue holds 12 @ 101.
        let second = PendingModify::new(105, (10.0, Some(100.0)), (12.0, Some(102.0)), false);
        assert!(
            p.note(key("c1"), second).is_none(),
            "the first is answered: the second is accepted"
        );
        assert!(
            p.on_row(key("c1"), &row(105, 12.0, Some(101.0), None)).is_none(),
            "a late row of the first modify's terms proves nothing of the second"
        );
        assert!(matches!(
            p.on_row(key("c1"), &row(105, 12.0, Some(102.0), None)),
            Some(Event::OrderModified(m)) if m.new_price == Some(102.0)
        ));
    }

    #[test]
    fn an_unattributed_rejection_is_the_modifies_only_when_exactly_one_is_open() {
        let mut p = PendingModifies::default();
        assert!(!p.any_open());
        assert!(p.sole_open().is_none());
        p.note(key("c1"), pending_limit());
        assert!(p.any_open());
        assert_eq!(p.sole_open(), Some(key("c1")));
        p.note(key("c2"), PendingModify::new(106, (1.0, Some(5.0)), (1.0, Some(6.0)), false));
        assert!(p.sole_open().is_none(), "two open: nothing to pick");
        assert!(p.refuse_unattributed(key("c3"), "x").is_none());
        match p.refuse_unattributed(key("c1"), "price") {
            Some(Event::OrderModifyRejected(r)) => assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalIbkrOrder::ModifyRefusalUnattributed { words: "price".into() }
                    .checked_error(),
                "the venue's refusal: {r:?}"
            ),
            other => panic!("expected OrderModifyRejected, got {other:?}"),
        }
        assert_eq!(p.len(), 1);
    }

    #[test]
    fn a_rejection_naming_the_order_refuses_the_modify_and_an_ended_order_drops_it() {
        let mut p = PendingModifies::default();
        p.note(key("c1"), pending_limit());
        assert!(p.has_order(105));
        assert!(!p.has_order(106));
        assert!(p.refuse_for_order(106, "x").is_none());
        match p.refuse_for_order(105, "price outside limits") {
            Some(Event::OrderModifyRejected(r)) => {
                assert_eq!(r.order_client_id, key("c1"));
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    RefusalIbkrOrder::ModifyRefusedByTws { words: "price outside limits".into() }
                        .checked_error(),
                    "the venue's refusal: {r:?}"
                );
            }
            other => panic!("expected OrderModifyRejected, got {other:?}"),
        }
        p.note(key("c1"), pending_limit());
        p.forget(key("c1"));
        assert_eq!(p.len(), 0, "the order ended: the modify is moot");
    }
}
