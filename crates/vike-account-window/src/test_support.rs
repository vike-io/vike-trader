//! The fixtures the Account window's unit tests share: an empty venue block and a mount.

use vike_execution::{BalanceMode, PositionView, VenueBlock};
use vike_model::TradingState;

pub(crate) fn venue_block(venue: &str, positions: Vec<PositionView>) -> VenueBlock {
    VenueBlock {
        account_code: None,
        order_client_id_shape: None,
        venue: vike_model::Venue::from_word(venue).expect("a venue"),
        account: None,
        route_key: vike_model::accounts::account_keys::AccountRef::from_word(venue).expect("a key"),
        stand_in: false,
        symbol: String::new(),
        extra_symbols: Default::default(),
        tier: None,
        balance: 0.0,
        realized_pnl: 0.0,
        commissions_paid: 0.0,
        funding_paid: 0.0,
        balance_mode: BalanceMode::Delta,
        contract_values: Default::default(),
        contract_value_default: vike_model::ContractValue::default(),
        admits_symbols: false,
        quote_rates: Vec::new(),
        quote_rates_in: Default::default(),
        ledger_currency: Default::default(),
        currency_assumed: false,
        colliding_fills_refused: 0,
        commissions_unconverted: 0,
        commissions_at_stale_rate: 0,
        equity: 0.0,
        unrealized: 0.0,
        missing_prices: 0,
        margin_used: 0.0,
        free_buying_power: 0.0,
        margin_ratio: 0.0,
        commission_schedule: None,
        trading_state: TradingState::Active,
        trading_status: None,
        positions,
    }
}

/// A mount on `route_key` (`""`: a node that predates the field) at `tier` (`None`: not said), each word read as the
/// wire's reader reads it.
pub(crate) fn mount(
    route_key: &str,
    tier: Option<&str>,
) -> vike_tradehub_client::wire::MountViewWire {
    vike_tradehub_client::wire::MountViewWire {
        order_client_id_code: None,
        strategy: "spread_maker".into(),
        params: String::new(),
        // `live` reads `true` for a demo account: it must never be what a row says.
        live: true,
        venue: Some("bybit".into()),
        symbol: Some("BTCUSDT".into()),
        interval: Some("1m".into()),
        mount_id: None,
        typed_params: None,
        asset_class: None,
        latched: false,
        stopped: false,
        stop_cause: None,
        route_key: (!route_key.is_empty()).then(|| route_key.into()),
        tier: tier.map(Into::into),
        not_running: false,
        refused: false,
        building: false,
        sandbox: None,
        error: None,
    }
}
