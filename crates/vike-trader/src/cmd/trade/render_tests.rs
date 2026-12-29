use super::*;
use vike_model::TradingState;
use vike_tradehub_client::wire::{CoreSnapshotWire, OrderViewWire};

fn snap_with(orders: Vec<OrderViewWire>) -> CoreSnapshotWire {
    let mut s = CoreSnapshotWire::empty();
    s.orders = orders;
    s
}

fn order(order_client_id: &str, venue: &str, symbol: &str) -> OrderViewWire {
    OrderViewWire {
        data_delay: None,
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: venue.into(),
        account: None,
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::from_stored("limit"),
        price: Some(100.0),
        trigger_price: None,
        status: "working".into(),
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        age_ms: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    }
}

/// A venue block with every field the type requires (no `Default` derive), the balance/margin
/// numbers zeroed since this module's rows never read them.
fn venue_block(
    venue: &str,
    account: Option<&str>,
    positions: Vec<PositionViewWire>,
) -> VenueBlockWire {
    VenueBlockWire {
        account_code: None,
        order_client_id_shape: None,
        trading_status: None,
        venue: venue.into(),
        balance: 0.0,
        realized_pnl: 0.0,
        commissions_paid: 0.0,
        funding_paid: 0.0,
        equity: 0.0,
        unrealized: 0.0,
        missing_prices: 0,
        margin_used: 0.0,
        free_buying_power: 0.0,
        trading_state: TradingState::Active,
        positions,
        account: account.map(|l| vike_tradehub_client::wire::account_label(Some(l))),
        route_key: None,
        symbols: Vec::new(),
        tier: None,
        contract_values: Vec::new(),
        admits_symbols: false,
        quote_rates: Vec::new(),
        quote_rates_in: None,
        ledger_currency: None,
        currency_assumed: false,
        balance_is_own_book: false,
    }
}

#[path = "render_tests/mounts.rs"]
#[cfg(test)]
mod mounts;
#[path = "render_tests/order_terms.rs"]
#[cfg(test)]
mod order_terms;
#[path = "render_tests/orders.rs"]
#[cfg(test)]
mod orders;
#[path = "render_tests/positions.rs"]
#[cfg(test)]
mod positions;
