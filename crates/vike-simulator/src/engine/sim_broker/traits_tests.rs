//! `modify_order`, the in-place modify of a resting order: its prices land where the core's law
//! (`vike_model::modified_prices`) puts them on the request type the order was placed as ([`order_type_of`]), on
//! every kind. A limit-on-close and a limit auction order take a new limit price; before the law, a price modify of
//! either was dropped unread (only a limit and the three trigger kinds took one).

use vike_model::{OrderKind, OrderResting};

use super::{limit_and_trigger, modify_order, order_type_of};

fn resting(kind: OrderKind, price: Option<f64>) -> OrderResting {
    OrderResting { price, ..OrderResting::new(kind, 1, 1.0) }
}

#[test]
fn a_price_modify_lands_on_a_limit_on_close_and_a_limit_auction_order() {
    for kind in [OrderKind::LimitClose, OrderKind::AuctionOpen, OrderKind::AuctionClose] {
        let mut o = resting(kind, Some(100.0));
        modify_order(&mut o, None, Some(2.0), Some(101.0), None);
        assert_eq!((o.size, o.price, o.limit), (2.0, Some(101.0), None), "{kind:?}");
        assert_eq!(
            limit_and_trigger(&o),
            (Some(101.0), None),
            "{kind:?}: its one price is its limit"
        );
    }
}

#[test]
fn each_kind_states_the_request_type_it_was_placed_as() {
    use vike_model::OrderType as T;
    let cases = [
        (OrderKind::LimitClose, Some(100.0), T::Limit),
        (OrderKind::AuctionClose, Some(100.0), T::Limit),
        (OrderKind::AuctionClose, None, T::Market),
        (OrderKind::MarketClose, None, T::Market),
        (OrderKind::StopLimit, Some(105.0), T::StopLimit),
        (OrderKind::TrailingLimit, None, T::TrailingLimit),
    ];
    for (kind, price, want) in cases {
        assert_eq!(order_type_of(&resting(kind, price)), want, "{kind:?} {price:?}");
    }
}
