//! [`OrderBroker::place_on_terms`]'s DEFAULT, the answer of an engine that works no termed order: plain terms are
//! [`OrderBroker::place`] itself, any other is refused by name and nothing is placed.

use super::*;
use crate::{OrderTerms, RefusalOrderTerms, TimeInForce};

/// [`OrderBrokerMock`] under the seam's default `place_on_terms`: every verb it names is the mock's.
#[derive(Default)]
struct NoTerms(OrderBrokerMock);

impl OrderBroker for NoTerms {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> crate::OrderStrategyId {
        self.0.place(symbol, label, side, qty, order, reduce_only)
    }
    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<crate::OrderStrategyId> {
        self.0.place_group(symbol, legs)
    }
    fn modify(
        &mut self,
        _: crate::OrderStrategyId,
        _: Option<f64>,
        _: Option<f64>,
        _: Option<f64>,
    ) {
    }
    fn cancel(&mut self, _: crate::OrderStrategyId) {}
    fn deny(
        &mut self,
        symbol: SymbolId,
        label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> crate::OrderStrategyId {
        self.0.deny(symbol, label, qty, error)
    }
    fn average_price(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn position(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn price(&self, _: SymbolId) -> f64 {
        0.0
    }
    fn equity(&self) -> f64 {
        0.0
    }
    fn bars(&self, _: SymbolId) -> &[Bar] {
        &[]
    }
    fn index(&self) -> usize {
        0
    }
    fn now(&self) -> i64 {
        0
    }
}

const LIMIT: OrderPlacement = OrderPlacement::Limit { price: 100.0 };

/// One limit placed on `terms` through the default.
fn placed_on(terms: OrderTerms) -> OrderBrokerMock {
    let mut broker = NoTerms::default();
    broker.place_on_terms(SymbolId::OWN, "t", 1, 2.0, LIMIT, false, terms);
    broker.0
}

/// What `why` leaves: nothing placed, one denial under the order's label carrying `why`.
fn denied(broker: &OrderBrokerMock, why: RefusalOrderTerms) {
    assert!(broker.placed.is_empty(), "{why:?}: placed {:?}", broker.placed);
    assert_eq!(broker.denied, vec![("t".to_string(), why.error_code())]);
}

/// Plain terms are `place` itself: the same arguments reach it, the same id comes back, nothing is denied.
#[test]
fn plain_terms_reach_place() {
    let mut termed = NoTerms::default();
    let id = termed.place_on_terms(SymbolId::OWN, "e", -1, 2.5, LIMIT, true, OrderTerms::default());
    let mut plain = OrderBrokerMock::default();
    assert_eq!(id, plain.place(SymbolId::OWN, "e", -1, 2.5, LIMIT, true));
    assert_eq!(termed.0.placed, plain.placed);
    assert!(termed.0.denied.is_empty());
}

/// Every lifetime but `gtc` is refused by name on an engine that works none, `gtd` with its expiry too.
#[test]
fn a_lifetime_on_an_engine_without_the_verb_is_denied_by_name() {
    for &tif in TimeInForce::ALL.iter().filter(|&&tif| tif != TimeInForce::Gtc) {
        let gtd_expiry = (tif == TimeInForce::Gtd).then_some(60_000);
        let broker = placed_on(OrderTerms { time_in_force: tif, gtd_expiry, release: None });
        denied(&broker, RefusalOrderTerms::LifetimeOffEngine { tif });
    }
}

/// A release is refused by name on an engine that holds none, its instant in the refusal.
#[test]
fn a_release_on_an_engine_without_the_verb_is_denied_by_name() {
    denied(
        &placed_on(OrderTerms { release: Some(5_000), ..OrderTerms::default() }),
        RefusalOrderTerms::ReleaseOffEngine { at: 5_000 },
    );
}

/// An expiry on `gtc` is no plain order: refused, never placed with its expiry dropped.
#[test]
fn an_expiry_without_gtd_is_denied() {
    denied(
        &placed_on(OrderTerms { gtd_expiry: Some(60_000), ..OrderTerms::default() }),
        RefusalOrderTerms::LifetimeOffEngine { tif: TimeInForce::Gtc },
    );
}
