//! EventBus — defer-and-deliver FIFO. Re-entrancy semantics below.
//!
//! Python: `publish` appends to a deque; if a drain is already running the call returns
//! (the event is DEFERRED to the back of the FIFO); otherwise it drains, delivering each
//! event to every subscriber before the next event. That ordering is load-bearing: OCO
//! auto-cancel publishes `OrderCanceled` while `OrderFilled` is being delivered, and the
//! cancel must land AFTER every subscriber saw the fill.
//!
//! Rust twin: the single-writer core owns bus + handler, so callback re-entrancy is
//! impossible by construction — instead a handler pushes follow-on events into an
//! [`EventBusOutbox`], and the drain loop appends them to the back of the same FIFO. Byte-identical
//! delivery order, borrow-checker-clean.

use std::collections::VecDeque;
use vike_model::events::Event;

/// Events a handler publishes while handling an event (Python: `bus.publish` inside a drain).
#[derive(Debug, Default)]
pub struct EventBusOutbox(pub VecDeque<Event>);

impl EventBusOutbox {
    pub fn publish(&mut self, event: Event) {
        self.0.push_back(event);
    }
}

/// What a handler DID with an event — the fold's verdict, reported to its caller so a downstream
/// reaction keys off the fold's ACCEPTANCE, not the event: `vike_core`'s live OTO/OCO drive must
/// not cancel an OCO sibling or arm OTO children for an `OrderFilled` that
/// `Engine::on_event` dropped (an unknown order client id, counted into `events_dropped_order_unknown`).
///
/// A handler answers [`Applied`](Self::Applied) only when the event actually changed state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventBusFold {
    /// The handler folded the event into its state — a legitimate transition.
    Applied,
    /// The handler DROPPED it and state is unchanged: an unknown order-client-id, an illegal FSM
    /// transition, a reconnect replay, an event for a symbol/venue this engine does not own, or a
    /// non-finite venue number. Nothing downstream may treat a dropped event as having happened.
    Dropped,
}

/// The single logical subscriber of the core loop (the engine).
pub trait EventHandler {
    /// Fold `event` into state, reporting whether it was [`EventBusFold::Applied`] or [`EventBusFold::Dropped`].
    fn on_event(&mut self, event: &Event, outbox: &mut EventBusOutbox) -> EventBusFold;

    /// [`Self::on_event`] of an event its publisher knows the order of, by the core's number (decision 0317: the core
    /// finds an answer's order by its key once, and the fold reads no name). A handler that keeps no numbers folds it as
    /// [`Self::on_event`].
    fn on_event_numbered(
        &mut self,
        event: &Event,
        _order: Option<crate::OrderCoreId>,
        outbox: &mut EventBusOutbox,
    ) -> EventBusFold {
        self.on_event(event, outbox)
    }
}

/// FIFO event queue with Python's defer-and-deliver drain.
#[derive(Debug, Default)]
pub struct EventBus {
    queue: VecDeque<Event>,
    /// re-entrancy latch — structurally unreachable in the single-writer core, kept so the
    /// semantics stay explicit (and exercised by the parity test's chained publisher)
    draining: bool,
    /// every event delivered, in order — the GUI echo seam (tapped into the lossy observer
    /// channel) and the fixtures' delivery-order assertion
    pub delivered: Vec<Event>,
    /// events that were mid-fold when a handler panicked (audit C4) — salvaged by the drain
    /// guard instead of being dropped, so the runtime can journal the lost terminal.
    poisoned: Vec<Event>,
    /// Whether an event is dropped where it folded instead of staying in `delivered`
    /// ([`Self::drop_folded_events`]); `false` on every bus but a history core's.
    drop_folded: bool,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// **Drop each event where it folded, from here on**: `delivered` keeps only an `OrderCancelRejected` (the
    /// core's record of a sent cancel reads it back, `vike_core`'s `drain_delivered`). For a history core
    /// (`vike_core::history::CoreStepper`), whose recent-events ring is off and so reads nothing else of the log;
    /// no live core sets it. The fold itself is untouched: every event still reaches the handler, in order.
    pub fn drop_folded_events(&mut self) {
        self.drop_folded = true;
    }

    /// Take the delivery log (runtime folds it into the bounded recent-events ring each
    /// batch — the log itself must not grow unbounded on a live core).
    pub fn take_delivered(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.delivered)
    }

    /// Take the events salvaged from a mid-fold handler panic (audit C4). The runtime drains this
    /// after its `catch_unwind` fires and journals each as a lost terminal, so a panic can never
    /// silently strand an order. Empty on the happy path.
    pub fn take_poisoned(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.poisoned)
    }

    /// Whether [`Self::publish`] would fold an event at once and drop it where it folded: nothing queued, no drain
    /// running, and a bus that drops folded events ([`Self::drop_folded_events`]). The one state in which a caller
    /// may fold an event itself instead, as `vike_core`'s history core folds its own book's events: every handler call
    /// the same, nothing left behind in the log.
    pub fn folds_in_place(&self) -> bool {
        self.drop_folded && !self.draining && self.queue.is_empty()
    }

    /// Keep `event`, lost to a handler panic while a caller folded it itself ([`Self::folds_in_place`]), as a drain's
    /// guard keeps one: [`Self::take_poisoned`] hands it out.
    pub fn salvage(&mut self, event: Event) {
        self.poisoned.push(event);
    }

    /// Publish + drain: delivers `event` (and everything it transitively publishes) to
    /// `handler` in FIFO order. Follow-on events from the handler's outbox are appended to
    /// the BACK of the queue — delivered after all already-queued events, never recursively.
    ///
    /// Returns the [`EventBusFold`] verdict for **the event passed in**, so a caller that reacts to an
    /// event can condition on the engine having actually accepted it. Follow-on events drained by
    /// the same call have their own verdicts, which are not reported (no caller reacts to them; the
    /// site that publishes them is the one that would).
    ///
    /// ⚠ THE DEFERRED BRANCH answers [`EventBusFold::Applied`]. It is structurally unreachable in the
    /// single-writer core — `draining` can only be set by a `publish` higher in the same call
    /// stack, and `Engine::on_event` publishes into its `EventBusOutbox` rather than back into the
    /// bus — so it exists only for the parity test's chained publisher, where `Dropped` would
    /// invent a new way to orphan a legitimate bracket. A caller that genuinely needs the verdict
    /// of a DEFERRED event must not use this seam.
    ///
    /// UNWIND-SAFE like Python's `try/finally`: if a handler panics mid-drain the latch is
    /// cleared on the way out (drop guard), so after the runtime's catch_unwind the next
    /// publish drains normally — undelivered events stay queued, exactly the Python
    /// semantics. Without it one in-drain panic would silently defer every later event forever.
    ///
    /// The event is MOVED once, into `delivered`, and folded where it lies: with nothing queued (every publish but
    /// the one after a mid-drain panic) it skips the queue, so an event is not copied in, out and into the log.
    pub fn publish<H: EventHandler>(&mut self, event: Event, handler: &mut H) -> EventBusFold {
        self.publish_numbered(event, None, handler)
    }

    /// [`Self::publish`] of an event whose order its publisher numbered `order`: the event handed in folds through
    /// [`EventHandler::on_event_numbered`] with it, every follow-on (and an event a deferred drain takes) as
    /// [`Self::publish`] folds it.
    pub fn publish_numbered<H: EventHandler>(
        &mut self,
        event: Event,
        order: Option<crate::OrderCoreId>,
        handler: &mut H,
    ) -> EventBusFold {
        if self.draining {
            self.queue.push_back(event);
            return EventBusFold::Applied; // deferred — the running drain will deliver it (see the ⚠ above)
        }
        // FIFO: what a panicked drain left queued folds before this event, which then waits its turn.
        let mut next = if self.queue.is_empty() {
            Some(event)
        } else {
            self.queue.push_back(event);
            None
        };
        // the number names the event handed in, which folds first when nothing was queued
        let mut numbered = next.as_ref().and(order);
        self.draining = true;
        // The guard clears the latch AND salvages the event being folded if `on_event` panics: the event is logged
        // in `delivered` before it folds and `in_flight` says so until the fold returns, so an event still in flight
        // at Drop time was lost to a panic and moves from `delivered` to `poisoned`.
        struct DrainGuard<'a> {
            draining: &'a mut bool,
            delivered: &'a mut Vec<Event>,
            poisoned: &'a mut Vec<Event>,
            in_flight: bool,
        }
        impl Drop for DrainGuard<'_> {
            fn drop(&mut self) {
                *self.draining = false;
                if self.in_flight
                    && let Some(event) = self.delivered.pop()
                {
                    self.poisoned.push(event);
                }
            }
        }
        let mut guard = DrainGuard {
            draining: &mut self.draining,
            delivered: &mut self.delivered,
            poisoned: &mut self.poisoned,
            in_flight: false,
        };
        // The verdict for the event this call was handed: the FIRST one folded (`draining` was false,
        // so the queue was empty). Follow-on outbox events belong to their own publishers.
        let mut first: Option<EventBusFold> = None;
        let drop_folded = self.drop_folded;
        while let Some(event_value) = next.take().or_else(|| self.queue.pop_front()) {
            guard.delivered.push(event_value);
            guard.in_flight = true;
            let mut outbox = EventBusOutbox::default();
            let fold = handler.on_event_numbered(
                guard.delivered.last().expect("logged at loop top"),
                numbered.take(),
                &mut outbox,
            );
            // clean fold: the event stays logged, Drop won't poison it
            guard.in_flight = false;
            // ...or, on a bus that drops folded events, is dropped where it lies (no move)
            if drop_folded && !matches!(guard.delivered.last(), Some(Event::OrderCancelRejected(_)))
            {
                let logged = guard.delivered.len() - 1;
                guard.delivered.truncate(logged);
            }
            first.get_or_insert(fold);
            self.queue.append(&mut outbox.0); // defer-and-deliver: handler publishes go to the back
        }
        // `None` is unreachable (the loop always pops at least the event just pushed); it would mean
        // nothing was folded, for which `Applied` would be the wrong answer.
        first.unwrap_or(EventBusFold::Dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_model::events::OrderSubmitted;
    use vike_order_sessions::test_support::key;

    struct PanicOn(&'static str);
    impl EventHandler for PanicOn {
        fn on_event(&mut self, event: &Event, _outbox: &mut EventBusOutbox) -> EventBusFold {
            if let Event::OrderSubmitted(e) = event {
                assert_ne!(e.order_client_id, key(self.0), "boom");
            }
            EventBusFold::Applied
        }
    }

    /// Folds anything whose order client id is not `"drop-me"`, so a caller can observe both verdicts.
    struct DropsOne;
    impl EventHandler for DropsOne {
        fn on_event(&mut self, event: &Event, _outbox: &mut EventBusOutbox) -> EventBusFold {
            match event {
                Event::OrderSubmitted(e) if e.order_client_id == key("drop-me") => {
                    EventBusFold::Dropped
                }
                _ => EventBusFold::Applied,
            }
        }
    }

    fn sub(order_client_id: &str) -> Event {
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: key(order_client_id),
            timestamp: 0,
        })
    }

    /// `publish` reports the handler's verdict for the event it was HANDED, which is what lets a
    /// caller keep a downstream reaction (the live OTO/OCO drive) off a dropped event.
    #[test]
    fn publish_reports_the_handlers_verdict_for_the_published_event() {
        let mut bus = EventBus::new();
        let mut handler = DropsOne;
        assert_eq!(bus.publish(sub("keep"), &mut handler), EventBusFold::Applied);
        assert_eq!(bus.publish(sub("drop-me"), &mut handler), EventBusFold::Dropped);
    }

    /// The verdict belongs to the PUBLISHED event, never to a follow-on the handler queued: a
    /// handler that folds the first event and drops a chained one must still report `Applied`.
    #[test]
    fn the_verdict_is_the_published_events_not_a_follow_ons() {
        struct Chains(bool);
        impl EventHandler for Chains {
            fn on_event(&mut self, event: &Event, outbox: &mut EventBusOutbox) -> EventBusFold {
                match event {
                    Event::OrderSubmitted(e) if e.order_client_id == key("head") => {
                        outbox.publish(sub("tail"));
                        EventBusFold::Applied
                    }
                    _ => {
                        self.0 = true; // the follow-on WAS delivered
                        EventBusFold::Dropped
                    }
                }
            }
        }
        let mut bus = EventBus::new();
        let mut handler = Chains(false);
        assert_eq!(bus.publish(sub("head"), &mut handler), EventBusFold::Applied);
        assert!(handler.0, "the chained follow-on must still be delivered");
        assert_eq!(bus.take_delivered().len(), 2, "both events delivered by the one drain");
    }

    /// A panic mid-fold must SALVAGE the in-flight event (audit C4) instead of dropping it — a
    /// lost terminal OrderFilled/Canceled/Rejected would otherwise strand the FSM forever. The
    /// event lands in `poisoned` for the runtime to journal, and the bus keeps delivering.
    #[test]
    fn panic_mid_fold_salvages_the_in_flight_event() {
        let mut bus = EventBus::new();
        let mut handler = PanicOn("boom");
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bus.publish(sub("boom"), &mut handler);
        }));
        assert!(res.is_err(), "handler panic must propagate");
        let poisoned: Vec<vike_model::orders::client_id::OrderIdKey> = bus
            .take_poisoned()
            .into_iter()
            .map(|event| match event {
                Event::OrderSubmitted(e) => e.order_client_id,
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(poisoned, vec![key("boom")], "the panicking event must be salvaged, not lost");
        // Bus keeps working, and the salvaged event is NOT re-folded (moved out of the queue).
        bus.publish(sub("after"), &mut handler);
        let delivered: Vec<vike_model::orders::client_id::OrderIdKey> = bus
            .take_delivered()
            .into_iter()
            .map(|event| match event {
                Event::OrderSubmitted(e) => e.order_client_id,
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(delivered, vec![key("after")]);
    }

    /// An in-drain handler panic must clear the latch (Python's finally) so the bus keeps
    /// delivering afterwards — the runtime's panic policy depends on it.
    #[test]
    fn draining_latch_survives_handler_panic() {
        let mut bus = EventBus::new();
        let mut handler = PanicOn("boom");
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bus.publish(sub("boom"), &mut handler);
        }));
        assert!(poisoned.is_err(), "handler panic must propagate to the runtime guard");
        bus.publish(sub("after"), &mut handler);
        let delivered: Vec<vike_model::orders::client_id::OrderIdKey> = bus
            .take_delivered()
            .into_iter()
            .map(|event| match event {
                Event::OrderSubmitted(e) => e.order_client_id,
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(delivered, vec![key("after")], "bus must keep delivering after a panic");
    }

    #[test]
    fn a_bus_that_drops_folded_events_folds_every_one_and_logs_only_a_cancel_reject() {
        struct Counts(Vec<vike_model::orders::client_id::OrderIdKey>);
        impl EventHandler for Counts {
            fn on_event(&mut self, event: &Event, outbox: &mut EventBusOutbox) -> EventBusFold {
                if let Event::OrderSubmitted(e) = event {
                    self.0.push(e.order_client_id);
                    if e.order_client_id == key("head") {
                        outbox.publish(sub("tail"));
                    }
                }
                EventBusFold::Applied
            }
        }
        let refused = Event::OrderCancelRejected(vike_model::events::OrderCancelRejected {
            order_client_id: key("r"),
            timestamp: 0,
            error: None,
        });
        let mut bus = EventBus::new();
        bus.drop_folded_events();
        let mut handler = Counts(Vec::new());
        assert_eq!(bus.publish(sub("head"), &mut handler), EventBusFold::Applied);
        bus.publish(refused.clone(), &mut handler);
        assert_eq!(
            handler.0,
            [key("head"), key("tail")],
            "every event folds, a follow-on included"
        );
        assert_eq!(bus.take_delivered(), vec![refused], "only the cancel reject stays logged");
        // a panic mid-fold still salvages the event
        let mut panics = PanicOn("boom");
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bus.publish(sub("boom"), &mut panics);
        }));
        assert!(res.is_err());
        assert_eq!(bus.take_poisoned(), vec![sub("boom")]);
        assert!(bus.take_delivered().is_empty());
    }
}
